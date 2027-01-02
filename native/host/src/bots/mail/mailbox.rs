//! ML.Box: the mailroom folded from the log (ConvSet, MailPosted, MailMarked, MailTagged, a room's posts and members). Conversations, the headers of each
//! (newest first), the ids seen, and each bot's marks. Orderings and counts the requests need (slice 2) are computed from these on demand.
use super::{head, Conv, Hdr};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// ML.Mark: one bot's state on a conversation
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Mark { pub bot: String, pub conv: String, pub status: String, pub seen: u64, pub until: u64, pub tags: Vec<String> }

/// ML.Run: a mailroom run (a thread working one conversation for a bot)
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Run { pub thread: String, pub bot: String, pub conv: String, pub mail: String, pub at: u64, pub live: bool }
/// ML.Decision
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Decision { pub id: String, pub bot: String, pub conv: String, pub run: String, pub text: String, pub reason: String, pub at: u64 }

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Box {
    /// thread -> run; "<bot>/<conv>" -> the live run's thread; bot -> live runs; bot -> charter; bot -> decisions, newest first
    pub runs: HashMap<String, Run>, active: HashMap<String, String>, live_counts: HashMap<String, u64>, charters: HashMap<String, String>, decisions: HashMap<String, Vec<Decision>>,
    pub convs: HashMap<String, Conv>,
    /// a conversation's headers, newest first (Headers.add)
    pub mails: HashMap<String, Vec<Hdr>>,
    ids: HashSet<String>,
    /// "<bot>/<conv>" -> mark
    pub marks: HashMap<String, Mark>,
    /// Box.names: lower-cased bot name -> id, and id -> lower-cased name
    names: HashMap<String, String>,
    /// Secondary O(1) indexes over `runs`, rebuilt on checkpoint load (`rebuild_indexes`) and maintained in `run_set`.
    #[serde(skip)] indexes_ready: bool,
    #[serde(skip)] bound_mails: HashSet<String>,
    /// bot -> sorted ascending `(at, thread)` for O(recent) `run_capped` checks without scanning 10k+ runs.
    #[serde(skip)] recent_runs_by_bot: HashMap<String, Vec<(u64, String)>>,
    /// Shared O(1) set of keys in `runs` where `!is_mail_run_id(tid)` for zero-clone `visibility_for`.
    #[serde(skip)] non_mail_id_runs: Arc<HashSet<String>>,
}

fn parts_add(mut xs: Vec<String>, k: &str) -> Vec<String> { if !xs.iter().any(|x| x == k) { xs.insert(0, k.to_string()) } xs }
/// BT.Room.members.of: one entry per line, empty lines dropped
pub fn lines_of(s: &str) -> Vec<String> { s.split('\n').filter(|x| !x.is_empty()).map(str::to_string).collect() }
/// M.MailRoom.parts: its bots, then the person (the recursion ends in ["person"])
pub fn room_parts(members: &[String]) -> Vec<String> { members.iter().map(|m| format!("bot:{m}")).chain(std::iter::once("person".to_string())).collect() }

impl Box {
    pub fn conv(&self, id: &str) -> Conv { self.convs.get(id).cloned().unwrap_or_default() }
    pub fn has(&self, id: &str) -> bool { self.ids.contains(id) }
    pub fn headers(&self, conv: &str) -> &[Hdr] { self.mails.get(conv).map_or(&[], Vec::as_slice) }
    /// Box.newest
    pub fn newest(&self, conv: &str) -> Hdr { self.headers(conv).first().cloned().unwrap_or_default() }
    pub fn mark_of(&self, bot: &str, conv: &str) -> Mark { self.marks.get(&format!("{bot}/{conv}")).cloned().unwrap_or_default() }
    fn mark(&mut self, m: Mark) { self.marks.insert(format!("{}/{}", m.bot, m.conv), m); }
    pub fn bot_named(&mut self, id: &str, name: &str) { self.bot_deleted(id); let l = name.to_lowercase(); self.names.insert(format!("id:{id}"), l.clone()); self.names.insert(format!("name:{l}"), id.into()); }
    pub fn bot_deleted(&mut self, id: &str) { if let Some(n) = self.names.remove(&format!("id:{id}")) { self.names.remove(&format!("name:{n}")); } }
    /// Box.sender: the address a name in a room post stands for
    pub fn sender(&self, from: &str) -> String {
        if from == "you" || from == "person" { return "person".into() }
        match self.names.get(&format!("name:{}", from.to_lowercase())) { Some(id) => format!("bot:{id}"), None => if self.names.contains_key(&format!("id:{from}")) { format!("bot:{from}") } else { from.into() } }
    }

    /// Box.conv_put: store a conversation; a bot that left its parts loses its mark, a bot in them without one gets an open mark
    fn conv_put(&mut self, c: Conv) {
        let old = self.conv(&c.id);
        for p in &old.parts { if let Some(bot) = p.strip_prefix("bot:") { if !c.parts.contains(p) { self.marks.remove(&format!("{bot}/{}", old.id)); } } }
        self.convs.insert(c.id.clone(), c.clone());
        for p in &c.parts { if let Some(bot) = p.strip_prefix("bot:") { if self.mark_of(bot, &c.id).bot.is_empty() { self.mark(Mark { bot: bot.into(), conv: c.id.clone(), status: "open".into(), ..Default::default() }) } } }
    }
    /// Box.conv_set (ConvSet): a conversation's metadata; made and last start when it is new
    pub fn conv_set(&mut self, id: &str, subject: &str, kind: &str, parts: Vec<String>, project: &str, tags: Vec<String>, at: u64) {
        let old = self.conv(id); let new = old.id.is_empty();
        self.conv_put(Conv { id: id.into(), subject: subject.into(), kind: kind.into(), parts, project: project.into(), tags, made: if new { at } else { old.made }, last: if new { at } else { old.last }, n: old.n });
    }
    /// Box.mail (MailPosted): once per id; the conversation counts it and every bot in it but the sender has it unread
    pub fn mail(&mut self, m: Hdr) {
        if self.has(&m.id) { return }
        let old = self.conv(&m.conv); let missing = old.id.is_empty();
        let parts = if missing { parts_add(parts_add(old.parts.clone(), &m.from), &m.to) } else { old.parts.clone() };
        let c = Conv { id: m.conv.to_string(), subject: if missing { m.head.clone() } else { old.subject.clone() }, kind: if missing { super::conv_mail_kind(&m.conv, &m.kind) } else { old.kind.clone() },
            parts, project: old.project.clone(), tags: old.tags.clone(), made: if missing { m.at } else { old.made }, last: m.at.max(old.last), n: old.n + 1 };
        self.conv_put(c.clone());
        let hs = self.mails.entry(m.conv.to_string()).or_default();
        match hs.first() { None => hs.push(m.clone()), Some(h) => if m.at >= h.at { hs.insert(0, m.clone()) } else { hs.insert(1, m.clone()) } } // Headers.add: a mail not newer than the head goes second
        self.ids.insert(m.id.clone());
        for p in &c.parts { if let Some(bot) = p.strip_prefix("bot:") { if *p != m.from { let o = self.mark_of(bot, &c.id); self.mark(Mark { bot: bot.into(), conv: c.id.clone(), status: "unread".into(), seen: o.seen, until: 0, tags: o.tags }) } } }
    }
    /// Box.marked (MailMarked), Box.tagged (MailTagged)
    pub fn marked(&mut self, bot: &str, conv: &str, status: &str, seen: u64, until: u64) { let o = self.mark_of(bot, conv); self.mark(Mark { bot: bot.into(), conv: conv.into(), status: status.into(), seen, until, tags: o.tags }) }
    pub fn tagged(&mut self, bot: &str, conv: &str, tags: Vec<String>) { let o = self.mark_of(bot, conv); self.mark(Mark { bot: bot.into(), conv: conv.into(), status: o.status, seen: o.seen, until: o.until, tags }) }
    /// MailRoom.post: a room post is a mail of its room's conversation while the mailroom is off (with it on, Mail.room files it)
    pub fn room_post(&mut self, id: &str, room: &str, from: &str, text: &str, at: u64) {
        let cid = format!("room:{room}");
        if room.starts_with("dm:") && self.conv(&cid).id.is_empty() { // a direct room has no RoomSet: both participants once
            let ps: Vec<String> = room[3..].split(':').map(str::to_string).collect();
            let parts = if let [a, b] = ps.as_slice() { vec![self.sender(a), self.sender(b)] } else { vec![] };
            self.conv_set(&cid, room, "room", parts, "", vec![], at);
        }
        let s = self.sender(from);
        self.mail(Hdr { id: id.into(), conv: (&cid).into(), from: s.into(), to: cid.into(), kind: "room".into(), r#ref: room.into(), want: "fyi".into(), head: head(text), size: text.chars().count() as u64, at });
    }
    /// RoomSet: the room's conversation
    pub fn room_set(&mut self, id: &str, name: &str, members: &str, at: u64) { self.conv_set(&format!("room:{id}"), name, "room", room_parts(&lines_of(members)), "", vec![], at) }

    /// Box.due: the marks snoozed until no later than `now`, oldest wake first
    pub fn due(&self, now: u64) -> Vec<Mark> { let mut v: Vec<Mark> = self.marks.values().filter(|m| m.status == "snoozed" && m.until > 0 && m.until <= now).cloned().collect(); v.sort_by(|a, b| a.until.cmp(&b.until).then_with(|| a.conv.cmp(&b.conv)).then_with(|| a.bot.cmp(&b.bot))); v }
    // ---- runs (Box.run_*, Box.charter, Box.decision) ----
    /// After a checkpoint is read: its lists doubled as they were read, and most conversations never get another mail.
    pub fn rebuild_indexes(&mut self) {
        for hs in self.mails.values_mut() { hs.shrink_to_fit() }
        self.bound_mails.clear();
        self.bound_mails.reserve(self.runs.len());
        self.recent_runs_by_bot.clear();
        let mut non_mail = HashSet::new();
        for (tid, r) in &self.runs {
            if !crate::state::is_mail_run_id(tid) {
                non_mail.insert(tid.clone());
            }
            if !r.mail.is_empty() {
                self.bound_mails.insert(r.mail.clone());
            }
            self.recent_runs_by_bot.entry(r.bot.clone()).or_default().push((r.at, r.thread.clone()));
        }
        for v in self.recent_runs_by_bot.values_mut() {
            v.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        }
        self.non_mail_id_runs = Arc::new(non_mail);
        self.indexes_ready = true;
    }
    /// O(1) shared snapshot of all keys in `self.runs` where `!is_mail_run_id(tid)`.
    pub fn non_mail_id_runs(&self) -> Arc<HashSet<String>> {
        if self.indexes_ready || self.runs.is_empty() {
            Arc::clone(&self.non_mail_id_runs)
        } else {
            Arc::new(
                self.runs
                    .keys()
                    .filter(|tid| !crate::state::is_mail_run_id(tid))
                    .cloned()
                    .collect(),
            )
        }
    }
    /// O(1) check for whether any run is already bound to `mail_id` (avoids O(all runs) linear scan).
    pub fn has_run_for_mail(&self, mail_id: &str) -> bool {
        if self.runs.is_empty() { return false; }
        if self.indexes_ready {
            if mail_id.is_empty() {
                self.runs.values().any(|r| r.mail.is_empty())
            } else {
                self.bound_mails.contains(mail_id)
            }
        } else {
            self.runs.values().any(|r| r.mail == mail_id)
        }
    }
    /// O(live) iterator over currently live runs backed by `self.active` (avoids O(all runs) linear scan).
    pub fn live_runs(&self) -> impl Iterator<Item = &Run> {
        self.active.values().filter_map(|th| self.runs.get(th).filter(|r| r.live))
    }
    /// O(recent) iterator of thread IDs for `bot` with `r.at > since`.
    pub fn recent_run_threads<'a>(&'a self, bot: &str, since: u64) -> Vec<&'a str> {
        if self.runs.is_empty() { return Vec::new(); }
        if self.indexes_ready {
            let Some(v) = self.recent_runs_by_bot.get(bot) else { return Vec::new(); };
            v.iter().rev().take_while(|(at, _)| *at > since).map(|(_, th)| th.as_str()).collect()
        } else {
            self.runs.values().filter(|r| r.bot == bot && r.at > since).map(|r| r.thread.as_str()).collect()
        }
    }
    pub fn run_of(&self, thread: &str) -> Option<&Run> { self.runs.get(thread) }
    /// Box.live: the thread of the bot's live run on a conversation, "" when none
    pub fn live(&self, bot: &str, conv: &str) -> String { self.active.get(&format!("{bot}/{conv}")).cloned().unwrap_or_default() }
    pub fn live_n(&self, bot: &str) -> u64 { self.live_counts.get(bot).copied().unwrap_or(0) }
    /// Box.run_end: a live run finishes; its conversation is free and the bot has one run fewer
    pub fn run_end(&mut self, thread: &str) {
        let Some(r) = self.runs.get(thread).cloned() else { return };
        if !r.live { return }
        self.runs.insert(thread.into(), Run { live: false, ..r.clone() });
        self.active.remove(&format!("{}/{}", r.bot, r.conv));
        let n = self.live_n(&r.bot); self.live_counts.insert(r.bot.clone(), n.saturating_sub(1));
    }
    /// Box.run_set (RunSet): the thread's old run and the bot's live run on that conversation end first
    pub fn run_set(&mut self, thread: &str, bot: &str, conv: &str, mail: &str, at: u64) {
        if self.runs.is_empty() {
            self.indexes_ready = true;
        }
        self.run_end(thread); let old = self.live(bot, conv); self.run_end(&old);
        let prev = self.runs.insert(thread.into(), Run { thread: thread.into(), bot: bot.into(), conv: conv.into(), mail: mail.into(), at, live: true });
        if self.indexes_ready {
            if let Some(old_r) = prev {
                if let Some(v) = self.recent_runs_by_bot.get_mut(&old_r.bot) {
                    if let Some(pos) = v.iter().rposition(|(t, th)| *t == old_r.at && th == &old_r.thread) {
                        v.remove(pos);
                    }
                }
            }
            if !mail.is_empty() {
                self.bound_mails.insert(mail.into());
            }
            if !crate::state::is_mail_run_id(thread) && !self.non_mail_id_runs.contains(thread) {
                Arc::make_mut(&mut self.non_mail_id_runs).insert(thread.into());
            }
            let v = self.recent_runs_by_bot.entry(bot.into()).or_default();
            if v.last().map_or(true, |(last_at, _)| at >= *last_at) {
                v.push((at, thread.into()));
            } else {
                let pos = v.partition_point(|(t, _)| *t <= at);
                v.insert(pos, (at, thread.into()));
            }
        }
        self.active.insert(format!("{bot}/{conv}"), thread.into());
        let n = self.live_n(bot); self.live_counts.insert(bot.into(), n + 1);
    }
    /// Box.charter: the bot's, else the default
    pub fn charter(&self, bot: &str) -> String { self.charters.get(bot).filter(|t| !t.is_empty()).cloned().unwrap_or_else(|| CHARTER_DEFAULT.into()) }
    pub fn charter_set(&mut self, bot: &str, text: &str) { self.charters.insert(bot.into(), text.into()); }
    /// Box.decisions: the newest n of a bot's
    pub fn decisions(&self, bot: &str, n: usize) -> Vec<Decision> { self.decisions.get(bot).map(|d| d.iter().take(n).cloned().collect()).unwrap_or_default() }
    pub fn decision(&mut self, d: Decision) { let v = self.decisions.entry(d.bot.clone()).or_default(); v.insert(0, d); v.truncate(200); }
}
/// Charter.default
pub const CHARTER_DEFAULT: &str = "may: file, tag, snooze, answer status questions, relaunch a failed launched thread once\nescalate: everything else to the bot; money, external or irreversible actions to the person.";

#[cfg(test)]
mod tests {
    use super::*;
    /// A checkpoint an older build wrote reads, and is written back, letter for letter (the shared fields are plain strings in it), and the lists keep no spare room.
    #[test] fn a_saved_box_reads_and_writes_the_same_and_its_lists_are_packed() {
        let hdr = |i: u64| serde_json::json!({"id":format!("m{i}"),"conv":"pair:a","from":"person","to":"bot:b","kind":"note","ref":"","want":if i % 2 == 0 { "act" } else { "fyi" },"head":format!("h \"{i}\" ü"),"size":i,"at":100 - i});
        let saved = serde_json::json!({"runs":{},"active":{},"live_counts":{},"charters":{},"decisions":{},"convs":{},"mails":{"pair:a":(0..21).map(hdr).collect::<Vec<_>>()},"ids":[],"marks":{},"names":{}});
        let mut b: Box = serde_json::from_str(&saved.to_string()).unwrap();
        assert!(b.mails["pair:a"].capacity() > 21, "read one at a time, the list doubled past its length");
        b.rebuild_indexes();
        assert_eq!(b.mails["pair:a"].capacity(), 21);
        assert_eq!(serde_json::to_value(&b).unwrap(), saved);
        // a mail folded after that goes first, as ever
        b.mail(Hdr { id: "new".into(), conv: "pair:a".into(), from: "bot:b".into(), to: "person".into(), want: "fyi".into(), at: 500, ..Default::default() });
        assert_eq!((b.headers("pair:a").len(), b.newest("pair:a").id.as_str()), (22, "new"));
    }
}
