//! What the hub-side policies read of a thread's entries, kept as a small summary per thread instead of the entries
//!: the newest time, whether the person wrote in it, which of their messages count as
//! theirs, the newest reply and its time, and when it last wrote to each thread. Bounded by threads and thread pairs.
use super::json::nat_read;
use crate::state::{link_from, State};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Store adjacent UTF-8 IDs without per-message allocations. Byte lengths
/// retain empty IDs and arbitrary separators. Checkpoints stay arrays of strings.
#[derive(Clone, Default, Debug)]
pub struct RecentIds {
    text: String,
    lengths: std::collections::VecDeque<u8>,
    long: std::collections::VecDeque<usize>,
}

impl RecentIds {
    fn push(&mut self, id: &str) {
        if self.lengths.len() == 64 {
            let prefix = match self.lengths.pop_front().unwrap() { 255 => self.long.pop_front().unwrap(), n => n as usize };
            self.text.drain(..prefix);
            if self.text.capacity() > 8192 && self.text.len() + id.len() < self.text.capacity()/4 {
                self.text.shrink_to_fit();
            }
        }
        // A single byte for common IDs. An escape consumes the next
        // full-width length and preserves arbitrarily long UTF-8 names.
        if id.len() >= 255 { self.long.push_back(id.len()); }
        self.lengths.push_back(id.len().min(255) as u8);
        self.text.push_str(id);
    }
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        let mut long = self.long.iter();
        self.lengths.iter().scan(self.text.as_str(), move |rest, &n| {
            let len = if n == 255 { *long.next().unwrap() } else { n as usize };
            let (id, tail) = rest.split_at(len);
            *rest = tail;
            Some(id)
        })
    }
}

impl serde::Serialize for RecentIds {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut list = s.serialize_seq(Some(self.lengths.len()))?;
        for id in self.iter() { list.serialize_element(id)?; }
        list.end()
    }
}

impl<'de> serde::Deserialize<'de> for RecentIds {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut out = Self::default();
        for id in Vec::<String>::deserialize(d)? { out.push(&id); }
        Ok(out)
    }
}

#[test]
fn recent_ids_keep_checkpoint_order_and_utf8() {
    let mut ids = RecentIds::default();
    let mut expected = Vec::new();
    for n in 0..130 {
        let id = if n%7 == 0 { String::new() } else { format!("💬\0{n}") };
        ids.push(&id);
        expected.push(id);
    }
    let old = serde_json::to_vec(&expected[66..]).unwrap();
    assert_eq!(serde_json::to_vec(&ids).unwrap(), old);
    let loaded: RecentIds = serde_json::from_slice(&old).unwrap();
    assert!(loaded.iter().eq(ids.iter()));
}

#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Sum {
    /// the newest `at` of any entry filed under the thread (messages, acts, links it sent)
    pub quiet: u64,
    /// the person (or anyone) wrote a user message in it
    pub found: bool,
    /// the first two user messages of its own that Mail.classify reads as the person's (the seed excludes at most one)
    pub person: Vec<String>,
    /// id of its newest own assistant message, and the time of the newest
    pub output: String,
    pub output_at: u64,
    /// the text (first 2000 characters) of its newest own user message and assistant reply: what the summary writer reads (Sum.last)
    pub last_user: Box<str>,
    pub last_reply: Box<str>,
    /// the newest time it sent a link message into each thread (key: the target thread)
    pub sent: HashMap<String, u64>,
    /// id of the newest message the person typed in it (Policy.person: a user message of its own that Policy.direct reads as theirs)
    pub person_id: String,
    /// that message's whole text: what the thread's Retry sends again (Retry.last). Kept empty in lean mode (hydrated from Store via `last_person_seq`).
    #[serde(default)]
    pub last_person: String,
    /// 1-based log line of `person_id`, so lean mode hydrates Retry text from `Store` on demand instead of holding every thread's full prompt in RAM.
    #[serde(default)]
    pub last_person_seq: u32,
    /// the first line (at most 200 characters) of its newest assistant message: what a "told" record says it was told (Told.first of Told.last)
    pub reply_line: String,
    /// the ids of its newest messages (at most 64): `Shelve.input.seen` asks whether a message was already posted to the thread
    pub recent_msgs: RecentIds,
}
#[derive(Clone, Default, Debug, serde::Serialize, serde::Deserialize)]
pub struct Ext {
    /// TaskDelivered: tasks whose result was handed on
    pub delivered: HashSet<String>,
    pub sum: HashMap<String, Sum>,
    /// task index, kept by the fold so the writer-path checks do not scan the task table (it only grows): a parent's unfinished tasks, and
    /// the tasks whose child is a thread (smallest task id first: the one `parent_of` reads)
    pub kids_open: HashMap<String, u32>,
    pub child_tasks: HashMap<String, BTreeSet<String>>,
    /// MailPosted launch mails, newest time per "<sender thread>\t<to address>": the receipts `Auto.old.reports` reads before the one-time migration
    /// (autosettle.version "1"). Bounded by thread pairs.
    pub reports: HashMap<String, u64>,
    /// MemorySaved/MemoryForgot: each bot memory's kind, the characters of its <memory> line (bots/mail/route.rs `mem_line`) and when it changed, by
    /// "<bot>\u{1f}<key>": the Context panel says what a bot's turn starts with. Bounded by the memories.
    #[serde(default)] pub mems: std::collections::BTreeMap<String, (String, u32, u64)>,
    /// SessionSet/TurnQueued: when a thread's agent session last began afresh (a new id, or cleared) and when it was last handed the conversation
    /// (`handoff:*`) and why. Bounded by threads.
    #[serde(default)] pub sess: HashMap<String, Sess>,
    /// RunSet threads whose `conv` starts with `"routine:"`, so `fam.rs` attributes their tokens to `"routines"` rather than `"runs"` (mailroom triage).
    #[serde(default)] pub routine_runs: HashSet<String>,
    /// Last raw cumulative `[in, cread, cwrite, out, reasoning, cost]` seen per `"<thread>\u{1f}<sid>"` for historical Antigravity `t:<sid>:` TurnUsage events,
    /// so the fold recovers true per-turn deltas from logs written before `agy_cli.rs` stopped emitting `"turn": true`.
    #[serde(default)] pub agy_cum: HashMap<String, [u64; 6]>,
    /// Last `TurnChanged { state: "running", at }` timestamp (Unix seconds) per thread, and the computed wall-time duration (ms) of the last completed turn.
    #[serde(default)] pub turn_start: HashMap<String, u64>,
    #[serde(default)] pub last_dur_ms: HashMap<String, u64>,
}
#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Sess { pub began: u64, pub handed: u64, pub why: String }
/// Handoff.why: what a `handoff:*` queue id says it was
pub fn handoff_why(msg: &str) -> &'static str {
    let m = msg.strip_prefix("handoff:").unwrap_or("");
    if m.starts_with("switch:account") { "account switch" } else if m.starts_with("switch:") { "agent switch" } else if m.starts_with("give:") { "work handed in" } else if m.starts_with("back:") { "fork came back" } else { "fork" }
}

fn until(s: &str, end: char) -> String { s.chars().take_while(|c| *c != end).collect() }
fn drop_chars(s: &str, n: usize) -> String { s.chars().skip(n).collect() }
/// Mail.classify's kind for a message that is not a system one, the first rule that fits
pub fn classify_kind(from: &str, msg: &str, text: &str) -> &'static str {
    let head: String = text.chars().take(160).collect();
    let label = until(&head, ']');
    let base = |from: &str| if from.is_empty() { "person" } else if from.starts_with("bot:") { "bot" } else { "thread" };
    let has_room = label.contains(" in #");
    if head.starts_with("[message from ") && !has_room {
        if !from.is_empty() { return base(from) }
        let name = drop_chars(&label, 14);
        return if name.starts_with("person@") { "person" } else if name.contains('@') { "peer" } else { "bot" };
    }
    if head.starts_with("Backplane restarted while you were working") { return "carry" }
    if head.starts_with("[message from ") && has_room { return "room" }
    if head.starts_with("[routine: ") { return "routine" }
    if head.starts_with("[webhook: ") { return "hook" }
    if msg.starts_with("t:backplane:l") { return "lost" }
    let wake = { let w = until(&drop_chars(&head, 5), ':'); msg.contains(":lr-") && head.starts_with("Wake ") && head.contains(':') && !w.is_empty() && !w.contains(' ') };
    if wake { return "wake" }
    if from == "deploy" { return "deploy" }
    if from.starts_with("lock:") || msg.starts_with("t:lock:") { return "lock" }
    if msg.contains(":td-") || head.starts_with("[Backplane] Delegated task") { return "task" }
    if msg.contains(":lr-") || head.starts_with("[Backplane] Launched thread") { return "launch" }
    base(from)
}
/// Auto.direct: a message the person wrote themselves
pub fn direct(id: &str, text: &str) -> bool { classify_kind(link_from(id), id, text) == "person" }

/// one entry filed under `th` (and under its sender when a link message): the summary the policies read
pub fn on_post(st: &mut State, th: &str, id: &str, at: u64, msg: Option<(&str, &str)>) {
    let from = link_from(id).to_string();
    let seq = st.seq as u32 + 1; // State::seq increments after fold(), so current 1-based line is seq + 1
    let lean = st.lean;
    let own = st.ext.sum.entry(th.to_string()).or_default();
    own.quiet = own.quiet.max(at);
    if msg.is_some() {
        own.recent_msgs.push(id);
    }
    if from == th { let e = own.sent.entry(th.to_string()).or_insert(0); *e = (*e).max(at); }
    if let Some((role, text)) = msg {
        if role == "user" {
            own.found = true;
            own.last_user = text.chars().take(2000).collect::<String>().into_boxed_str();
            if own.person.len() < 2 && !own.person.iter().any(|x| x == id) && direct(id, text) { own.person.push(id.to_string()); }
            if super::turnend::policy_direct(id, text) {
                own.person_id = id.to_string();
                own.last_person_seq = seq;
                if lean { own.last_person.clear(); } else { own.last_person = text.to_string(); }
            }
        } else if role == "assistant" { own.output = id.to_string(); own.output_at = own.output_at.max(at); own.reply_line = super::turnend::told_first(text); own.last_reply = text.chars().take(2000).collect::<String>().into_boxed_str(); }
    }
    if !from.is_empty() && from != th {
        let s = st.ext.sum.entry(from).or_default();
        s.quiet = s.quiet.max(at);
        let e = s.sent.entry(th.to_string()).or_insert(0); *e = (*e).max(at);
    }
}
/// the task's (parent, child, finished) before a change, for `task_index`
pub fn task_before(st: &State, task: &str) -> Option<(String, String, bool)> { st.tasks.get(task).map(|t| (t.0.clone(), t.1.clone(), t.2)) }
/// keep the task indexes in step with a change of task `id`: take back what it was counted as, count what it is now
pub fn task_index(st: &mut State, id: &str, before: Option<(String, String, bool)>) {
    if let Some((p, c, term)) = before {
        if !term && !p.is_empty() { if let Some(n) = st.ext.kids_open.get_mut(&p) { *n = n.saturating_sub(1); if *n == 0 { st.ext.kids_open.remove(&p); } } }
        if !c.is_empty() { if let Some(s) = st.ext.child_tasks.get_mut(&c) { s.remove(id); if s.is_empty() { st.ext.child_tasks.remove(&c); } } }
    }
    if let Some((p, c, term)) = st.tasks.get(id).map(|t| (t.0.clone(), t.1.clone(), t.2)) {
        if !term && !p.is_empty() { *st.ext.kids_open.entry(p).or_insert(0) += 1; }
        if !c.is_empty() { st.ext.child_tasks.entry(c).or_default().insert(id.to_string()); }
    }
}
/// Task.of_child through the index: the thread's task (smallest id when it has several), as (parent, finished)
pub fn task_of_child<'a>(st: &'a State, child: &str) -> Option<(&'a str, bool)> {
    let id = st.ext.child_tasks.get(child)?.iter().next()?;
    st.tasks.get(id).map(|t| (t.0.as_str(), t.2))
}
/// Work.kids through the index: a thread's unfinished child tasks
pub fn open_kids(st: &State, parent: &str) -> usize { st.ext.kids_open.get(parent).copied().unwrap_or(0) as usize }

pub fn mail_posted(st: &mut State, id: &str, to: &str, kind: &str, at: u64) {
    if kind != "launch" { return }
    let e = st.ext.reports.entry(format!("{}\t{}", link_from(id), to)).or_insert(0); *e = (*e).max(at);
}
pub fn delivered(st: &mut State, task: &str) { st.ext.delivered.insert(task.to_string()); }
#[allow(dead_code)] pub fn digits(s: &str) -> Option<u64> { nat_read(s) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn classify_reads_the_person_and_the_envelopes() {
        // rust classify_reads_the_person_and_the_envelopes
        assert_eq!(classify_kind("", "m1-2", "hello"), "person");
        assert_eq!(classify_kind("", "m1", "[message from person@box] hi"), "person");
        assert_eq!(classify_kind("", "m1", "[message from bob@x] hi"), "peer");
        assert_eq!(classify_kind("", "m1", "[message from bot9] hi"), "bot");
        assert_eq!(classify_kind("a", "t:a:1", "[message from a] hi"), "thread");
        assert_eq!(classify_kind("", "m1", "[message from x in #room] hi"), "room");
        assert_eq!(classify_kind("", "m1", "[routine: daily] go"), "routine");
        assert_eq!(classify_kind("a", "t:a:lr-1", "x"), "launch");
        assert_eq!(classify_kind("a", "t:a:td-1", "x"), "task");
        assert_eq!(classify_kind("", "m1", "Backplane restarted while you were working"), "carry");
    }

    // the indexes against a plain scan of the task table, on a log with finished, cancelled, delivered, re-delegated and re-parented tasks
    #[test] fn the_task_indexes_equal_the_scan() {
        let mut st = State::new();
        let lines = [
            r#"{"$":"TaskDelegated","task":"k1","parent":"a","child":"b","depth":1,"provider":"x","model":"","at":1}"#,
            r#"{"$":"TaskDelegated","task":"k2","parent":"a","child":"c","depth":1,"provider":"x","model":"","at":2}"#,
            r#"{"$":"TaskDelegated","task":"k3","parent":"b","child":"d","depth":1,"provider":"x","model":"","at":3}"#,
            r#"{"$":"TaskStateSet","task":"k2","state":"cancelled","summary":"","at":4}"#,
            r#"{"$":"TaskStateSet","task":"k3","state":"running","summary":"","at":5}"#,
            r#"{"$":"TaskDelivered","task":"k2","at":6}"#,
            r#"{"$":"TaskDelegated","task":"k1","parent":"z","child":"b","depth":1,"provider":"x","model":"","at":7}"#, // k1 re-parented
            r#"{"$":"TaskDelegated","task":"k4","parent":"z","child":"b","depth":1,"provider":"x","model":"","at":8}"#, // a second task for child b
            r#"{"$":"TaskStateSet","task":"k4","state":"done","summary":"","at":9}"#,
            r#"{"$":"TaskStateSet","task":"ghost","state":"queued","summary":"","at":10}"#, // a task never delegated
            r#"{"$":"TaskDelegated","task":"k3","parent":"a","child":"e","depth":1,"provider":"x","model":"","at":11}"#, // k3 re-delegated to another child
            r#"{"$":"TaskStateSet","task":"k3","state":"failed","summary":"","at":12}"#,
            r#"{"$":"TaskDelegated","task":"k5","parent":"","child":"","depth":1,"provider":"x","model":"","at":13}"#,
        ];
        for (i, l) in lines.iter().enumerate() {
            st.apply_line(l);
            for th in ["a", "b", "c", "d", "e", "z", "ghost", "", "nobody"] {
                let kids = if th.is_empty() { 0 } else { st.pebble.active_task_count(th) };
                assert_eq!(open_kids(&st, th), kids, "open kids of {th:?} after line {i}");
                let scan = st.tasks.iter().filter(|(_, t)| t.1 == th && !th.is_empty()).min_by(|a, b| a.0.cmp(b.0)).map(|(_, t)| (t.0.as_str(), t.2));
                assert_eq!(task_of_child(&st, th), scan, "task of child {th:?} after line {i}");
            }
        }
        assert_eq!(open_kids(&st, "z"), 1, "k1 (re-parented, unfinished) counts under z; k4 is done");
        assert_eq!(task_of_child(&st, "b"), Some(("z", false)), "child b: k1 sorts before k4");
    }
}

#[test]
fn escaped_lengths_survive_fifo_turnover() {
    let ids: Vec<String> = (0..130).map(|i| "é".repeat(i * 3)).collect();
    let mut held = RecentIds::default();
    for id in &ids { held.push(id); }
    assert!(held.iter().eq(ids[66..].iter().map(String::as_str)));
}
