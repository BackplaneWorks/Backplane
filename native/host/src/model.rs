//! The Rust read model. Entries stay in events.jsonl; the model holds only indexes of them:
//! per thread (and per sender thread, for messages that came from another) the (seq, ord) of each
//! entry. `seq` is the 1-based line of the event, `ord` the entry ordinal (core/thin Index.post
//! numbers every message, activity and reminder in log order), exactly the store.db hub
//! keeps; a page is thinq's Q.sql.page over those indexes (law: same log, same pages).
use crate::plat::fs::FileExt;
use crate::store::Store;
#[path = "voice/mark.rs"]
pub mod voice_mark;
use anyhow::Result;
use serde::Deserialize;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;

pub const TOP: u64 = 140737488355328; // Q.top: no bound
pub const LOOKAHEAD: usize = 17;      // Ts.page: 17 more rows than the 32 shown

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ent { pub seq: u32, pub ord: u32 }

#[derive(Debug, Clone, PartialEq)]
pub struct Row { pub seq: u64, pub ord: u64, pub id: String, pub thread: String, pub src: String, pub kind: &'static str, pub role: String, pub akind: String, pub text: String, pub at: u64 }
impl Row {
    #[allow(dead_code)] // used by screen-audit
    pub fn json(&self) -> Value { json!([self.seq, self.ord, self.id, self.thread, self.src, self.kind, self.role, self.akind, self.text, self.at]) }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayCounts { pub remaining: u64, pub newer: u64, pub total: u64 }
#[derive(Debug, Clone, PartialEq)]
pub struct Page { pub display: Option<DisplayCounts>, pub ids: Vec<u64>, pub below: u64, pub above: u64, pub rows: Vec<Row> }

/// In-memory selection of entries for a page, computed under the `Model` lock in O(log N)
/// and hydrated from `Store` / `RowCache` without holding the `Model` lock.
#[derive(Debug, Clone)]
pub struct PagePicks { pub display: Option<DisplayCounts>, pub picks: Vec<Ent>, pub below: u64, pub above: u64, pub ids: Vec<u64> }

#[derive(Deserialize)]
struct RowEv<'a> {
    #[serde(rename = "$", borrow)] t: Cow<'a, str>,
    #[serde(borrow)] thread: Option<Cow<'a, str>>,
    #[serde(borrow)] msg: Option<Cow<'a, str>>,
    #[serde(borrow)] act: Option<Cow<'a, str>>,
    #[serde(borrow)] id: Option<Cow<'a, str>>,
    #[serde(borrow)] role: Option<Cow<'a, str>>,
    #[serde(borrow)] tone: Option<Cow<'a, str>>,
    #[serde(borrow)] kind: Option<Cow<'a, str>>,
    #[serde(borrow)] text: Option<Cow<'a, str>>,
    #[serde(borrow)] summary: Option<Cow<'a, str>>,
    #[serde(default)] push: Option<Value>,
    #[serde(rename = "personTurn")] person_turn: Option<bool>,
    at: Option<u64>,
}

/// `personTurn` on an input of a bot's conversation, or on the act that says a turn began with what waited: whose the replies after it are, said by who knew
/// (the actor: `agents::Actor::audience`). A row carries it in its kind: `turn:person`, `ride:backend`.
fn with_audience(kind: String, on: &str, person: Option<bool>) -> String {
    match person { Some(p) if matches!(on, "turn" | "ride") => format!("{on}:{}", if p { "person" } else { "backend" }), _ => kind }
}
/// What `with_audience` put there.
pub fn audience(akind: &str) -> Option<bool> {
    match akind { "turn:person" | "ride:person" => Some(true), "turn:backend" | "ride:backend" => Some(false), _ => None }
}

fn parse_row(ent: Ent, line: &str, cut: bool) -> Result<Row> {
    if let Ok(e) = serde_json::from_str::<RowEv<'_>>(line) {
        let s = |o: Option<Cow<'_, str>>| o.map(Cow::into_owned).unwrap_or_default();
        let at = e.at.unwrap_or(0);
        let (id, kind, role, akind, text) = match &*e.t {
            "MessagePosted" => {
                let p = e.push.filter(|v| v.is_object()).map(|v| format!("push{v}")).unwrap_or_default();
                (s(e.msg), "msg", s(e.role), with_audience(p, "turn", e.person_turn), s(e.text))
            }
            "ActivityLogged" => { let k = s(e.kind); let on = k.clone(); (s(e.act), "act", s(e.tone), with_audience(k, &on, e.person_turn), s(e.summary)) }
            _ => (format!("remind:{}:{}", s(e.id), at), "act", "remind".into(), "reminder".into(), s(e.text)),
        };
        let text = if cut && kind == "act" && role != "handoff" { text.chars().take(513).collect() } else { text };
        let (text, akind) = match (kind, voice_mark::split(&text)) { ("msg", (t, Some(m))) => (t, format!("voice{}", m.json())), (_, _) => (text, akind) };
        let th = s(e.thread);
        let src = { let f = link_from(&id); if !f.is_empty() && f != th { f.to_string() } else { String::new() } };
        return Ok(Row { seq: ent.seq as u64, ord: ent.ord as u64, id, thread: th, src, kind, role, akind, text, at });
    }
    let v: Value = serde_json::from_str(line)?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let at = v.get("at").and_then(Value::as_u64).unwrap_or(0);
    let (id, kind, role, akind, text) = match v["$"].as_str().unwrap_or("") {
        "MessagePosted" => {
            let p = v.get("push").filter(|x| x.is_object()).map(|x| format!("push{x}")).unwrap_or_default();
            (s("msg"), "msg", s("role"), with_audience(p, "turn", v["personTurn"].as_bool()), s("text"))
        }
        "ActivityLogged" => (s("act"), "act", s("tone"), with_audience(s("kind"), &s("kind"), v["personTurn"].as_bool()), s("summary")),
        _ => (format!("remind:{}:{}", s("id"), at), "act", "remind".into(), "reminder".into(), s("text")),
    };
    let text = if cut && kind == "act" && role != "handoff" /* a handoff's card is its text, whole */ { text.chars().take(513).collect() } else { text };
    // a spoken message (voice/mark.rs): its words alone; what its wrapper said rides in `akind` ("voice{...}"), which a message has no other use for
    let (text, akind) = match (kind, voice_mark::split(&text)) { ("msg", (t, Some(m))) => (t, format!("voice{}", m.json())), (_, _) => (text, akind) };
    let th = s("thread");
    let src = { let f = link_from(&id).to_string(); if !f.is_empty() && f != th { f } else { String::new() } };
    Ok(Row { seq: ent.seq as u64, ord: ent.ord as u64, id, thread: th, src, kind, role, akind, text, at })
}

/// Hydrate a slice of `Ent`s into `Row`s using a single batched `Store` row-cache lock and batched `get_many` for misses.
pub fn hydrate_rows(store: &Store, ents: &[Ent], cut: bool) -> Result<Vec<Row>> {
    if ents.is_empty() { return Ok(Vec::new()) }
    let cached_batch = store.cached_rows_batch(ents, cut);
    let mut out: Vec<Option<Row>> = Vec::with_capacity(ents.len());
    let mut misses: Vec<(usize, Ent)> = Vec::new();
    for (i, (&e, cached)) in ents.iter().zip(cached_batch.into_iter()).enumerate() {
        if let Some(cached) = cached {
            let mut r = (*cached).clone();
            r.ord = e.ord as u64;
            out.push(Some(r));
        } else {
            out.push(None);
            misses.push((i, e));
        }
    }
    if !misses.is_empty() {
        let lines_idx: Vec<usize> = misses.iter().map(|(_, e)| e.seq as usize - 1).collect();
        let raw = store.get_many(&lines_idx)?;
        let mut to_cache: Vec<(u32, std::sync::Arc<Row>)> = Vec::with_capacity(misses.len());
        for ((pos, e), line) in misses.into_iter().zip(raw) {
            let row = parse_row(e, &line, cut)?;
            to_cache.push((e.seq, std::sync::Arc::new(row.clone())));
            out[pos] = Some(row);
        }
        store.cache_rows_batch(&to_cache, cut);
    }
    Ok(out.into_iter().map(Option::unwrap).collect())
}

#[derive(Deserialize)]
struct Ev<'a> {
    #[serde(rename = "$", borrow)] t: Cow<'a, str>,
    #[serde(borrow)] thread: Option<Cow<'a, str>>, #[serde(borrow)] msg: Option<Cow<'a, str>>, #[serde(borrow)] act: Option<Cow<'a, str>>,
    #[serde(borrow)] id: Option<Cow<'a, str>>, at: Option<u64>,
    #[serde(borrow)] title: Option<Cow<'a, str>>, #[serde(borrow)] project: Option<Cow<'a, str>>, #[serde(borrow)] root: Option<Cow<'a, str>>,
    #[serde(borrow)] env: Option<Cow<'a, str>>, #[serde(borrow)] branch: Option<Cow<'a, str>>, #[serde(borrow)] worktree: Option<Cow<'a, str>>,
    #[serde(borrow)] provider: Option<Cow<'a, str>>, #[serde(borrow)] model: Option<Cow<'a, str>>, #[serde(borrow)] session: Option<Cow<'a, str>>,
    #[serde(borrow)] state: Option<Cow<'a, str>>, count: Option<u64>,
    #[serde(borrow)] tone: Option<Cow<'a, str>>,
    #[serde(borrow)] kind: Option<Cow<'a, str>>,
    #[serde(borrow)] key: Option<Cow<'a, str>>, #[serde(borrow)] value: Option<Cow<'a, str>>, #[serde(borrow)] role: Option<Cow<'a, str>>,
    #[serde(borrow)] text: Option<Cow<'a, str>>,
}

/// core/model Link.from: "t:<thread>:<rest>" names the thread a message came from.
pub fn link_from(id: &str) -> &str {
    match id.strip_prefix("t:") { Some(r) if r.contains(':') => r.split(':').next().unwrap_or(""), _ => "" }
}

/// Maximum number of recent `MessagePosted` log seqs kept per role on `ThreadMeta`.
const RECENT_MSG_SEQS_CAP: usize = 32;

fn push_recent_seq(seqs: &mut Vec<u32>, seq: u32) {
    if seqs.last() == Some(&seq) { return; }
    if seqs.len() >= RECENT_MSG_SEQS_CAP {
        let drop_n = seqs.len() - RECENT_MSG_SEQS_CAP + 1;
        seqs.drain(..drop_n);
    }
    seqs.push(seq);
}

/// What the hub needs to know of a thread without reading its entries (agents: where to run; views: its state).
#[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ThreadMeta { pub project: String, pub title: String, pub env: String, pub branch: String, pub worktree: String, pub provider: String, pub model: String,
    pub session: String, pub last_user_msg: String, pub last_entry: String, pub turn: String, pub pending: u64, pub created: u64, pub activity: u64, pub archived: bool, pub deleted: bool,
    /// the log line (1-based) of the thread's newest TurnChanged; 0 before its first turn. What `message.delete` reads to tell the messages of a running turn.
    #[serde(default)] pub turn_seq: u32,
    /// Bounded tail (oldest-first, up to 32) of 1-based log line seqs of `MessagePosted(role="user")` on this thread (own + sent).
    /// Lets `bots/tools.rs::turn_of` and `session::window_for` hydrate recent user messages in a single `store.get_many` call without scanning thousands of `ActivityLogged` entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub recent_user_seqs: Vec<u32>,
    /// Bounded tail (oldest-first, up to 32) of 1-based log line seqs of non-blank `MessagePosted(role="assistant")` on this thread (own + sent).
    /// Lets `session::window_for` hydrate the newest visible assistant reply in O(1) without scanning thousands of `ActivityLogged` entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub recent_assistant_seqs: Vec<u32> }
#[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProjectMeta { pub title: String, pub root: String, pub removed: bool }

/// Disk-backed slice of `Ent`s inside `ckpt/model.bin`, queried via `pread`.
#[derive(Clone, Copy, Debug)]
struct DiskSlice { off: u64, len: u32, last_seq: u32 }

/// Disk-backed read-only prefix of `Model` (`ckpt/model.bin`, fmt 2).
/// Keeps `settings` (160k+ keys), `all`, `own`, and `sent` on disk via `pread`
/// with a tiny 1-in-64 sparse index (~150 KB) for O(log N) setting lookups.
pub(crate) struct DiskModel {
    file: File,
    settings_off: u64,
    settings_end: u64,
    #[cfg_attr(not(test), allow(dead_code))]
    settings_count: usize,
    /// Every 64th setting key -> byte offset in `file` (relative to `0`).
    settings_idx: Vec<(Box<str>, u64)>,
    all_off: u64,
    all_len: usize,
    own: HashMap<Box<str>, DiskSlice>,
    sent: HashMap<Box<str>, DiskSlice>,
}

const SETTINGS_STRIDE: usize = 64;

impl DiskModel {
    fn all_at(&self, i: usize) -> Option<u32> {
        if i >= self.all_len { return None }
        let mut b = [0u8; 4];
        self.file.read_exact_at(&mut b, self.all_off + (i as u64) * 4).ok()?;
        Some(u32::from_le_bytes(b))
    }
    fn all_vec(&self) -> Vec<u32> {
        if self.all_len == 0 { return Vec::new() }
        let mut raw = vec![0u8; self.all_len * 4];
        if self.file.read_exact_at(&mut raw, self.all_off).is_err() { return Vec::new() }
        (0..self.all_len).map(|i| crate::ckpt::le32(&raw, i * 4)).collect()
    }
    fn read_slice(&self, s: DiskSlice) -> Vec<Ent> {
        if s.len == 0 { return Vec::new() }
        let mut raw = vec![0u8; (s.len as usize) * 8];
        if self.file.read_exact_at(&mut raw, s.off).is_err() { return Vec::new() }
        (0..s.len as usize).map(|i| Ent { seq: crate::ckpt::le32(&raw, i * 8), ord: crate::ckpt::le32(&raw, i * 8 + 4) }).collect()
    }
    // Same partition as before_seq, using only the sequence field. Search
    // after releasing the model lock, then read the selected range contiguously.
    fn before_in_slice(&self, s: DiskSlice, seq: u64) -> Option<usize> {
        // A cursor in one index can be past the other index's entire checkpoint.
        if (s.last_seq as u64) < seq { return Some(s.len as usize) }
        let (mut lo, mut hi) = (0, s.len as usize);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let mut raw = [0; 4];
            self.file.read_exact_at(&mut raw, s.off + mid as u64 * 8).ok()?;
            if (u32::from_le_bytes(raw) as u64) < seq { lo = mid + 1; }
            else { hi = mid; }
        }
        Some(lo)
    }
    fn read_slice_tail(&self, s: DiskSlice, n: usize) -> Vec<Ent> {
        let take = (s.len as usize).min(n);
        if take == 0 { return Vec::new() }
        let skip = (s.len as usize) - take;
        let mut raw = vec![0u8; take * 8];
        if self.file.read_exact_at(&mut raw, s.off + (skip as u64) * 8).is_err() { return Vec::new() }
        (0..take).map(|i| Ent { seq: crate::ckpt::le32(&raw, i * 8), ord: crate::ckpt::le32(&raw, i * 8 + 4) }).collect()
    }
    pub(crate) fn setting_seq(&self, key: &str) -> Option<u32> {
        if self.settings_idx.is_empty() { return None }
        let bi = match self.settings_idx.binary_search_by(|(k, _)| k.as_ref().cmp(key)) {
            Ok(i) => i,
            Err(0) => return None,
            Err(i) => i - 1,
        };
        let start = self.settings_idx[bi].1;
        let end = if bi + 1 < self.settings_idx.len() { self.settings_idx[bi + 1].1 } else { self.settings_end };
        let mut buf = vec![0u8; (end - start) as usize];
        self.file.read_exact_at(&mut buf, start).ok()?;
        let mut p = 0usize;
        while p + 6 <= buf.len() {
            let klen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
            p += 2;
            if p + klen + 4 > buf.len() { break }
            let k = std::str::from_utf8(&buf[p..p + klen]).ok()?;
            let seq = crate::ckpt::le32(&buf, p + klen);
            p += klen + 4;
            match k.cmp(key) {
                std::cmp::Ordering::Equal => return Some(seq),
                std::cmp::Ordering::Greater => return None,
                std::cmp::Ordering::Less => {}
            }
        }
        None
    }
    /// Batch lookup of multiple exact setting keys, reading each `settings_idx` disk block at most once.
    pub(crate) fn setting_seqs(&self, keys: &[String], out: &mut BTreeMap<String, u32>) {
        if self.settings_idx.is_empty() || keys.is_empty() { return }
        let mut by_block: Vec<(usize, &str)> = Vec::with_capacity(keys.len());
        for key in keys {
            let bi = match self.settings_idx.binary_search_by(|(k, _)| k.as_ref().cmp(key.as_str())) {
                Ok(i) => i,
                Err(0) => continue,
                Err(i) => i - 1,
            };
            by_block.push((bi, key.as_str()));
        }
        if by_block.is_empty() { return }
        by_block.sort_unstable();
        by_block.dedup();
        let mut buf = Vec::new();
        let mut idx = 0usize;
        while idx < by_block.len() {
            let bi = by_block[idx].0;
            let mut end_idx = idx + 1;
            while end_idx < by_block.len() && by_block[end_idx].0 == bi {
                end_idx += 1;
            }
            let start = self.settings_idx[bi].1;
            let end = if bi + 1 < self.settings_idx.len() { self.settings_idx[bi + 1].1 } else { self.settings_end };
            buf.resize((end - start) as usize, 0);
            if self.file.read_exact_at(&mut buf, start).is_ok() {
                let mut p = 0usize;
                let mut ki = idx;
                while p + 6 <= buf.len() && ki < end_idx {
                    let klen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
                    p += 2;
                    if p + klen + 4 > buf.len() { break }
                    let Ok(k) = std::str::from_utf8(&buf[p..p + klen]) else { break };
                    let seq = crate::ckpt::le32(&buf, p + klen);
                    p += klen + 4;
                    while ki < end_idx && by_block[ki].1 < k {
                        ki += 1;
                    }
                    if ki < end_idx && by_block[ki].1 == k {
                        out.insert(k.to_string(), seq);
                        ki += 1;
                    }
                }
            }
            idx = end_idx;
        }
    }
    pub(crate) fn settings_with_prefix(&self, prefix: &str, out: &mut BTreeMap<String, u32>) {
        if self.settings_idx.is_empty() { return }
        let mut bi = match self.settings_idx.binary_search_by(|(k, _)| k.as_ref().cmp(prefix)) {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) => i - 1,
        };
        let mut buf = Vec::new();
        while bi < self.settings_idx.len() {
            let start = self.settings_idx[bi].1;
            let end = if bi + 1 < self.settings_idx.len() { self.settings_idx[bi + 1].1 } else { self.settings_end };
            buf.resize((end - start) as usize, 0);
            if self.file.read_exact_at(&mut buf, start).is_err() { break }
            let mut p = 0usize;
            while p + 6 <= buf.len() {
                let klen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
                p += 2;
                if p + klen + 4 > buf.len() { break }
                if let Ok(k) = std::str::from_utf8(&buf[p..p + klen]) {
                    let seq = crate::ckpt::le32(&buf, p + klen);
                    if k.starts_with(prefix) {
                        out.insert(k.to_string(), seq);
                    } else if k > prefix {
                        return;
                    }
                }
                p += klen + 4;
            }
            bi += 1;
        }
    }
    fn all_settings(&self) -> BTreeMap<String, u32> {
        let mut out = BTreeMap::new();
        let len = (self.settings_end - self.settings_off) as usize;
        if len == 0 { return out }
        let mut buf = vec![0u8; len];
        if self.file.read_exact_at(&mut buf, self.settings_off).is_err() { return out }
        let mut p = 0usize;
        while p + 6 <= buf.len() {
            let klen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
            p += 2;
            if p + klen + 4 > buf.len() { break }
            if let Ok(k) = std::str::from_utf8(&buf[p..p + klen]) {
                out.insert(k.to_string(), crate::ckpt::le32(&buf, p + klen));
            }
            p += klen + 4;
        }
        out
    }
}

#[derive(Clone, Copy)]
enum SeqAt {
    Known(u64),
    Disk(usize),
}

/// O(1) stamp of a thread's `own` + `sent` entry slices + `DiskModel` identity for `WINDOW_PAGE_CACHE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ThreadPageStamp {
    pub disk_ptr: usize,
    pub own_disk_off: u64,
    pub own_disk_len: u32,
    pub own_tail_len: usize,
    pub own_last_seq: u32,
    pub own_last_ord: u32,
    pub sent_disk_off: u64,
    pub sent_disk_len: u32,
    pub sent_tail_len: usize,
    pub sent_last_seq: u32,
    pub sent_last_ord: u32,
}

#[derive(Clone)]
pub(crate) struct ThreadEntsSnap {
    disk: Option<std::sync::Arc<DiskModel>>,
    seq_at: SeqAt,
    keep: usize,
    omitted: Omitted,
    own_disk: Option<DiskSlice>,
    own_tail: Vec<Ent>,
    sent_disk: Option<DiskSlice>,
    sent_tail: Vec<Ent>,
}

#[derive(Clone, Copy, Default)]
struct Omitted { older: usize, newer: usize }

pub(crate) struct ResolvedThreadEnts {
    omitted: Omitted,
    own: Vec<Ent>,
    sent: Vec<Ent>,
    seq_at: u64,
}

impl ThreadEntsSnap {
    pub(crate) fn resolve(self) -> ResolvedThreadEnts {
        let seq_at = match self.seq_at {
            SeqAt::Known(s) => s,
            SeqAt::Disk(idx) => self.disk.as_ref().and_then(|d| d.all_at(idx)).map_or(TOP, |s| s as u64),
        };
        let mut omitted = self.omitted;
        let mut join = |slice: Option<DiskSlice>, tail: Vec<Ent>| {
            let (Some(d), Some(s)) = (&self.disk, slice) else { return tail };
            if s.len == 0 { return tail }
            let mut prefix = if self.keep == usize::MAX {
                d.read_slice(s)
            } else {
                // A RAM cursor follows every checkpoint entry.
                let end = match self.seq_at {
                    SeqAt::Known(_) => s.len as usize,
                    SeqAt::Disk(_) => d.before_in_slice(s, seq_at).unwrap_or(s.len as usize),
                };
                let take = end.min(self.keep - tail.len());
                omitted.newer += s.len as usize - end;
                omitted.older += end - take;
                d.read_slice_tail(DiskSlice { len: end as u32, ..s }, take)
            };
            prefix.extend(tail);
            prefix
        };
        let own = join(self.own_disk, self.own_tail);
        let sent = join(self.sent_disk, self.sent_tail);
        ResolvedThreadEnts { own, sent, seq_at, omitted }
    }
}

pub(crate) fn fold_member(tone: &str, kind: &str) -> bool {
    matches!(tone, "tool" | "step" | "thinking") || (tone == "info" && kind == "steer")
}

// Bound the payload even for an uninterrupted run of thousands of tools. Align the
// overflow boundary to the start of a block so it doesn't slide on every append.
const DISPLAY_BLOCK: usize = 128;
impl Page {
    /// For a run longer than one block, start the next drawer before the
    /// previous block leaves the page. This gives both pages a common header,
    /// even if no message fits and the only other row is the working indicator.
    pub(crate) fn fold_boundary(&self) -> Option<&str> {
        if self.display.is_none() || self.ids.len() <= DISPLAY_BLOCK { return None }
        let tail = (self.below as usize + self.rows.len()) % DISPLAY_BLOCK;
        self.rows.get(tail.checked_sub(1)?).map(|r| r.id.as_str())
    }
}

pub(crate) struct DisplaySnap {
    entries: ThreadEntsSnap,
    older_folds: usize,
    newer_folds: usize,
    folds: Vec<u32>,
}

impl DisplaySnap {
    /// Merge only the needed suffix of the two indexes. Keep raw ordinals for history
    /// and expansion. A drawer's children never spend the conversation's page budget.
    pub(crate) fn pick(self, limit: usize) -> (ResolvedThreadEnts, PagePicks) {
        let entries = self.entries.resolve();
        let (mut i, mut j) = (before_seq(&entries.own, entries.seq_at), before_seq(&entries.sent, entries.seq_at));
        let available = i + j + entries.omitted.older;
        let above = entries.omitted.newer + entries.own.len() - i + entries.sent.len() - j;
        let cap = DISPLAY_BLOCK + available % DISPLAY_BLOCK;
        let budget = limit.clamp(1, 32);
        let reserve = cap.min(available).min(budget + self.folds.len());
        let mut picks = Vec::with_capacity(reserve + LOOKAHEAD);
        let mut ids = Vec::with_capacity(reserve);
        let mut charged = 0;
        let mut folds = self.folds.as_slice();
        while i + j > 0 {
            let showing = charged < budget && ids.len() < cap;
            if !showing && picks.len() == ids.len() + LOOKAHEAD { break }
            let ent = if j == 0 || (i > 0 && entries.own[i-1].seq >= entries.sent[j-1].seq) {
                i -= 1;
                entries.own[i]
            } else {
                j -= 1;
                entries.sent[j]
            };
            picks.push(ent);
            if showing {
                ids.push(ent.ord as u64);
                if folds.last() == Some(&ent.ord) { folds = &folds[..folds.len()-1]; } else { charged += 1; }
            }
        }
        let newer = above.saturating_sub(self.newer_folds);
        let count = available.saturating_sub(self.older_folds);
        let display = Some(DisplayCounts {
            remaining: count.saturating_sub(charged) as u64,
            newer: newer as u64,
            total: (count + newer) as u64,
        });
        (entries, PagePicks { display, below: (available - picks.len()) as u64, picks, above: above as u64, ids })
    }
}

impl ResolvedThreadEnts {
    pub(crate) fn page_picks(&self, before: u64, limit: usize) -> PagePicks {
        let mut page = page_picks_from_slices(&self.own, &self.sent, before, self.seq_at, limit);
        page.below += self.omitted.older as u64;
        if before != 0 { page.above += self.omitted.newer as u64; }
        page
    }
    pub(crate) fn page_picks_before_ent(&self, oldest: Ent, limit: usize) -> PagePicks {
        let mut page = page_picks_from_slices(&self.own, &self.sent, oldest.ord as u64, oldest.seq as u64, limit);
        page.below += self.omitted.older as u64;
        page.above += self.omitted.newer as u64;
        page
    }
    pub(crate) fn latest_context_ents(&self, max_ents: usize) -> Vec<Ent> {
        let (mut i, mut j) = (self.own.len(), self.sent.len());
        let mut out = Vec::with_capacity(max_ents.min(self.own.len() + self.sent.len()));
        while out.len() < max_ents && (i > 0 || j > 0) {
            let take_own = match (i > 0, j > 0) {
                (true, true) => self.own[i - 1].seq >= self.sent[j - 1].seq,
                (true, false) => true,
                (false, true) => false,
                (false, false) => break,
            };
            if take_own { i -= 1; out.push(self.own[i]); } else { j -= 1; out.push(self.sent[j]); }
        }
        out
    }
}

pub(crate) struct TailEntsSnap {
    disk: Option<std::sync::Arc<DiskModel>>,
    own_disk: Option<DiskSlice>,
    own_tail: Vec<Ent>,
    n: usize,
}

impl TailEntsSnap {
    pub(crate) fn resolve(self) -> Vec<Ent> {
        if self.n == 0 {
            return Vec::new();
        }
        if self.own_tail.len() >= self.n {
            return self.own_tail.iter().rev().take(self.n).copied().collect();
        }
        let need = self.n - self.own_tail.len();
        let mut out = Vec::with_capacity(self.n.min(self.own_tail.len() + self.own_disk.map_or(0, |s| s.len as usize)));
        out.extend(self.own_tail.iter().rev().copied());
        if let (Some(d), Some(s)) = (&self.disk, self.own_disk) {
            let disk_tail = d.read_slice_tail(s, need);
            out.extend(disk_tail.into_iter().rev());
        }
        out
    }
}

/// Snapshot of a thread's `own` slice taken under `model.read()` so `DiskModel` preads run outside the lock.
#[derive(Clone)]
pub(crate) struct OwnEntsSnap {
    disk: Option<std::sync::Arc<DiskModel>>,
    own_disk: Option<DiskSlice>,
    own_ram: Vec<Ent>,
}
impl OwnEntsSnap {
    /// Total entry count and last 1-based log seq without reading `DiskModel`.
    pub(crate) fn tip(&self) -> (usize, u32) {
        let (dlen, dlast) = self.own_disk.map_or((0, 0), |s| (s.len as usize, s.last_seq));
        let total = dlen + self.own_ram.len();
        let last = self.own_ram.last().map_or(dlast, |e| e.seq);
        (total, last)
    }
    /// When `cached_len` falls in or right at the boundary of `own_ram` and matches `last_seq`,
    /// returns the appended tail `&self.own_ram[..]` without touching `DiskModel`.
    pub(crate) fn ram_delta(&self, cached_len: usize, last_seq: u32) -> Option<&[Ent]> {
        let (dlen, dlast) = self.own_disk.map_or((0, 0), |s| (s.len as usize, s.last_seq));
        if cached_len == 0 {
            return (dlen == 0).then_some(self.own_ram.as_slice());
        }
        if cached_len < dlen || cached_len > dlen + self.own_ram.len() {
            return None;
        }
        let rem = cached_len - dlen;
        let at_prev = if rem == 0 { dlast } else { self.own_ram[rem - 1].seq };
        (at_prev == last_seq).then_some(&self.own_ram[rem..])
    }
    /// Materialize the thread's own entries (oldest first) outside `model.read()`.
    pub(crate) fn read(self) -> Vec<Ent> {
        let mut own = match (&self.disk, self.own_disk) {
            (Some(d), Some(s)) => d.read_slice(s),
            _ => Vec::new(),
        };
        own.extend_from_slice(&self.own_ram);
        own
    }
}

fn page_picks_from_slices(own: &[Ent], sent: &[Ent], before: u64, seq_at: u64, limit: usize) -> PagePicks {
    let cap = limit.min(32);
    let lim = cap + LOOKAHEAD;
    let (a, b) = (before_seq(own, seq_at), before_seq(sent, seq_at));
    // Both indexes are appended in increasing ordinal and sequence order.
    // Merge backwards until the page and its lookahead are complete.
    let (mut i, mut j) = (a, b);
    let mut picks = Vec::with_capacity(lim.min(a + b));
    let mut ids = Vec::with_capacity(cap.min(a + b));
    while picks.len() < lim && i + j > 0 {
        let entry = if j == 0 || (i != 0 && own[i - 1].seq >= sent[j - 1].seq) {
            i -= 1;
            own[i]
        } else {
            j -= 1;
            sent[j]
        };
        let ord = entry.ord as u64;
        if ids.len() < cap && (before == 0 || ord < before) && ids.last() != Some(&ord) {
            ids.push(ord);
        }
        picks.push(entry);
    }
    let below = (i + j) as u64;
    let above = if before != 0 { ((own.len() - a) + (sent.len() - b)) as u64 } else { 0 };
    PagePicks { display: None, picks, below, above, ids }
}

static NEXT_SHARE_ROOTS_REV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[inline]
fn next_share_roots_rev() -> u64 {
    NEXT_SHARE_ROOTS_REV.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub struct Model {
    pub next_ord: u32,
    /// the log lines folded so far (every line counts, entries or not): where a checkpoint resumes
    pub lines: u32,
    disk: Option<std::sync::Arc<DiskModel>>,
    all: Vec<u32>,                          // tail of all[ord-1] = seq after disk.all_len
    // Append-only activity ordinals. MessageDeleted removes messages only, never these.
    folds: HashMap<String, Vec<u32>>,
    own: HashMap<String, Vec<Ent>>,         // thread -> tail (or materialized full) entries (seq ascending)
    sent: HashMap<String, Vec<Ent>>,        // thread -> tail (or materialized full) sent entries
    own_mat: HashSet<String>,               // threads whose `own` was materialized into RAM (after MessageDeleted)
    sent_mat: HashSet<String>,              // threads whose `sent` was materialized into RAM (after MessageDeleted)
    pub threads: HashMap<String, ThreadMeta>,
    /// Non-deleted threads whose `turn` is currently `"running"` or `"failed"`.
    /// Kept in exact sync across `TurnChanged`, `ThreadDeleted`, `ThreadCreated`, and checkpoint load.
    pub active_turns: HashSet<String>,
    /// Refcounted non-empty worktree paths of non-deleted threads.
    /// Kept in exact sync across `ThreadCreated`, `ThreadProjectSet`, `WorktreeSet`, `ThreadDeleted`,
    /// and checkpoint load so `files::share::refresh` never scans `threads` under `model.read`.
    pub active_worktrees: HashMap<String, usize>,
    /// Last change to project membership since load. Only compared within a live shell read.
    pub membership_seq: u32,
    /// Non-deleted threads with `!t.project.is_empty()`, grouped by `t.project` (empty buckets removed).
    pub threads_by_project: HashMap<String, ProjectThreadBucket>,
    /// Non-deleted threads with `t.pending > 0`.
    pub pending_threads: HashSet<String>,
    /// Exact count of non-deleted threads with `!t.project.is_empty() && !crate::state::is_mail_run_id(id)`.
    pub non_deleted_non_mail_project_count: usize,
    /// Exact count of non-deleted threads with `!crate::state::is_mail_run_id(id)` per non-empty project (zero entries removed).
    pub project_non_deleted_non_mail_count: HashMap<String, usize>,
    /// Non-deleted threads with `!t.project.is_empty() && id.starts_with("mailcoord-")`.
    pub non_deleted_mailcoord_project_threads: HashSet<String>,
    /// Non-deleted, non-archived threads with `t.activity > 0`, ordered by `(t.activity, id)`.
    pub recent_activity: BTreeSet<(u64, String)>,
    /// All non-deleted threads with `!t.project.is_empty()`, ordered by `(Reverse(t.activity), id)`
    /// (exact `(activity DESC, id ASC)` order for O(offset+limit) `thread_list` pagination).
    pub non_deleted_project_activity: BTreeSet<(std::cmp::Reverse<u64>, String)>,
    /// Refcounted normalized provider names (`""` -> `"claude"`) of non-deleted projectless threads,
    /// so `homemove::providers_and_bytes_fast` is O(providers) (~5 entries) instead of scanning all threads.
    pub projectless_provider_counts: HashMap<String, usize>,
    pub projects: HashMap<String, ProjectMeta>,
    /// Monotonic in-memory revision bumped only when a project root or thread worktree/deleted state
    /// read by `files::share::refresh` changes (never serialized; zero checkpoint impact).
    pub share_roots_rev: u64,
    /// Live setting deltas over `disk` (`Some(seq)` = set, `None` = removed). When `disk` is None, holds all settings.
    settings: BTreeMap<String, Option<u32>>,
    /// `MessageDeleted` lines not yet taken out of the indexes: (thread, message id, the delete's own log line). The index holds no ids, so the
    /// message's lines are found in the log (`settle`, right after the lines are applied: every caller that applies lines has the store). Never saved:
    /// a model with one waiting is not checkpointed.
    dead: Vec<(String, String, u32)>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            next_ord: 0,
            lines: 0,
            disk: None,
            all: Vec::new(),
            folds: HashMap::new(),
            own: HashMap::new(),
            sent: HashMap::new(),
            own_mat: HashSet::new(),
            sent_mat: HashSet::new(),
            threads: HashMap::new(),
            active_turns: HashSet::new(),
            active_worktrees: HashMap::new(),
            membership_seq: 0,
            threads_by_project: HashMap::new(),
            pending_threads: HashSet::new(),
            non_deleted_non_mail_project_count: 0,
            project_non_deleted_non_mail_count: HashMap::new(),
            non_deleted_mailcoord_project_threads: HashSet::new(),
            recent_activity: BTreeSet::new(),
            non_deleted_project_activity: BTreeSet::new(),
            projectless_provider_counts: HashMap::new(),
            projects: HashMap::new(),
            share_roots_rev: next_share_roots_rev(),
            settings: BTreeMap::new(),
            dead: Vec::new(),
        }
    }
}

/// Purely in-memory O(1)-insert, O(1)-swap-remove, O(1)-slice-chunked, activity-ordered set of
/// thread IDs belonging to a single project. Never serialized in checkpoints.
#[derive(Default, Debug, Clone)]
pub struct ProjectThreadBucket {
    ids: Vec<String>,
    pos: HashMap<String, usize>,
    by_activity: BTreeSet<(std::cmp::Reverse<u64>, String)>,
}

impl ProjectThreadBucket {
    #[inline]
    pub fn len(&self) -> usize {
        self.ids.len()
    }
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
    #[inline]
    pub fn as_slice(&self) -> &[String] {
        &self.ids
    }
    #[inline]
    pub fn iter(&self) -> std::slice::Iter<'_, String> {
        self.ids.iter()
    }
    #[inline]
    pub fn iter_by_activity(&self) -> impl Iterator<Item = &(std::cmp::Reverse<u64>, String)> {
        self.by_activity.iter()
    }
    #[inline]
    pub fn range_by_activity_after<'a>(
        &'a self,
        cursor: Option<&(std::cmp::Reverse<u64>, String)>,
    ) -> impl Iterator<Item = &'a (std::cmp::Reverse<u64>, String)> {
        use std::ops::Bound;
        let range = match cursor {
            Some(c) => self.by_activity.range((Bound::Excluded(c.clone()), Bound::Unbounded)),
            None => self.by_activity.range(..),
        };
        range
    }
    #[inline]
    pub fn contains(&self, id: &str) -> bool {
        self.pos.contains_key(id)
    }
    #[inline]
    pub fn insert_with_activity(&mut self, id: String, activity: u64) -> bool {
        if self.pos.contains_key(&id) {
            return false;
        }
        let idx = self.ids.len();
        self.by_activity.insert((std::cmp::Reverse(activity), id.clone()));
        self.ids.push(id.clone());
        self.pos.insert(id, idx);
        true
    }
    #[inline]
    pub fn remove_with_activity(&mut self, id: &str, activity: u64) -> bool {
        let Some(idx) = self.pos.remove(id) else {
            return false;
        };
        self.by_activity.remove(&(std::cmp::Reverse(activity), id.to_string()));
        self.ids.swap_remove(idx);
        if let Some(moved) = self.ids.get(idx) {
            self.pos.insert(moved.clone(), idx);
        }
        true
    }
    #[inline]
    pub fn update_activity(&mut self, id: &str, old_act: u64, new_act: u64) {
        if old_act == new_act || !self.pos.contains_key(id) {
            return;
        }
        self.by_activity.remove(&(std::cmp::Reverse(old_act), id.to_string()));
        self.by_activity.insert((std::cmp::Reverse(new_act), id.to_string()));
    }
}

impl<'a> IntoIterator for &'a ProjectThreadBucket {
    type Item = &'a String;
    type IntoIter = std::slice::Iter<'a, String>;
    fn into_iter(self) -> Self::IntoIter {
        self.ids.iter()
    }
}

/// Snapshot of `Model` setting deltas + `Arc<DiskModel>` taken under a brief `model.read()` guard
/// so disk `pread`s run completely outside the lock.
pub(crate) struct SettingsSnapshot {
    disk: Option<std::sync::Arc<DiskModel>>,
    prefixes: Vec<String>,
    ram_deltas: Vec<(String, Option<u32>)>,
    exact_ram: Vec<(String, Option<Option<u32>>)>,
}
impl SettingsSnapshot {
    pub(crate) fn resolve_seqs(self) -> BTreeMap<String, u32> {
        let mut out = BTreeMap::new();
        if let Some(d) = &self.disk {
            for p in &self.prefixes {
                d.settings_with_prefix(p, &mut out);
            }
        }
        for (k, v) in self.ram_deltas {
            match v {
                Some(s) => { out.insert(k, s); }
                None => { out.remove(&k); }
            }
        }
        let mut disk_misses: Vec<String> = Vec::new();
        for (k, ram) in self.exact_ram {
            match ram {
                Some(Some(s)) => { out.insert(k, s); }
                Some(None) => { out.remove(&k); }
                None => {
                    if self.disk.is_some() {
                        disk_misses.push(k);
                    }
                }
            }
        }
        if !disk_misses.is_empty() {
            if let Some(d) = &self.disk {
                d.setting_seqs(&disk_misses, &mut out);
            }
        }
        out
    }
}

/// Lightweight in-memory snapshot of `Model` taken under `model.read()` (no `serde_json`,
/// no `merged_settings()`, no `DiskModel` `pread` syscalls). Materialize into `ModelSave` outside the lock.
pub struct ModelSnapshot {
    pub lines: u32,
    next_ord: u32,
    disk: Option<std::sync::Arc<DiskModel>>,
    all: Vec<u32>,
    folds: HashMap<String, Vec<u32>>,
    own: HashMap<String, Vec<Ent>>,
    sent: HashMap<String, Vec<Ent>>,
    own_mat: HashSet<String>,
    sent_mat: HashSet<String>,
    threads: HashMap<String, ThreadMeta>,
    projects: HashMap<String, ProjectMeta>,
    settings: BTreeMap<String, Option<u32>>,
}
impl ModelSnapshot {
    fn merged_settings(&self) -> BTreeMap<String, u32> {
        let mut m = self.disk.as_ref().map_or_else(BTreeMap::new, |d| d.all_settings());
        for (k, v) in &self.settings {
            match v {
                Some(seq) => { m.insert(k.clone(), *seq); }
                None => { m.remove(k); }
            }
        }
        m
    }
    fn merged_all(&self) -> Vec<u32> {
        let mut v = self.disk.as_ref().map_or_else(Vec::new, |d| d.all_vec());
        v.extend_from_slice(&self.all);
        v
    }
    fn read_own(&self, thread: &str) -> Vec<Ent> {
        let mut out = if !self.own_mat.contains(thread) {
            self.disk.as_ref().and_then(|d| d.own.get(thread).copied().map(|s| d.read_slice(s))).unwrap_or_default()
        } else {
            Vec::new()
        };
        if let Some(t) = self.own.get(thread) { out.extend_from_slice(t); }
        out
    }
    fn read_sent(&self, thread: &str) -> Vec<Ent> {
        let mut out = if !self.sent_mat.contains(thread) {
            self.disk.as_ref().and_then(|d| d.sent.get(thread).copied().map(|s| d.read_slice(s))).unwrap_or_default()
        } else {
            Vec::new()
        };
        if let Some(t) = self.sent.get(thread) { out.extend_from_slice(t); }
        out
    }
    fn own_keys_sorted(&self) -> Vec<String> {
        let mut ks: HashSet<String> = self.own.keys().cloned().collect();
        if let Some(d) = &self.disk { for k in d.own.keys() { ks.insert(k.to_string()); } }
        let mut v: Vec<String> = ks.into_iter().collect(); v.sort(); v
    }
    fn sent_keys_sorted(&self) -> Vec<String> {
        let mut ks: HashSet<String> = self.sent.keys().cloned().collect();
        if let Some(d) = &self.disk { for k in d.sent.keys() { ks.insert(k.to_string()); } }
        let mut v: Vec<String> = ks.into_iter().collect(); v.sort(); v
    }
    /// Serialize `Meta`, merge settings, and read `DiskModel` slices completely off-lock.
    pub fn into_save(self) -> Result<ModelSave> {
        #[derive(serde::Serialize)]
        struct Meta<'a> {
            threads: &'a HashMap<String, ThreadMeta>,
            projects: &'a HashMap<String, ProjectMeta>,
            folds: &'a HashMap<String, Vec<u32>>,
        }
        let meta = serde_json::to_vec(&Meta { threads: &self.threads, projects: &self.projects, folds: &self.folds })?;
        let merged_s = self.merged_settings();
        let settings_count = merged_s.len();
        let mut settings_bin = Vec::with_capacity(settings_count * 40);
        for (k, seq) in &merged_s {
            let kb = k.as_bytes();
            let klen = kb.len().min(u16::MAX as usize) as u16;
            settings_bin.extend_from_slice(&klen.to_le_bytes());
            settings_bin.extend_from_slice(&kb[..klen as usize]);
            settings_bin.extend_from_slice(&seq.to_le_bytes());
        }
        let all_v = self.merged_all();
        let own_keys = self.own_keys_sorted();
        let sent_keys = self.sent_keys_sorted();
        let mut bin = Vec::with_capacity(all_v.len() * 4);
        for s in &all_v { bin.extend(s.to_le_bytes()); }
        let mut own_counts = Vec::with_capacity(own_keys.len());
        for k in own_keys {
            let v = self.read_own(&k);
            if !v.is_empty() {
                for e in &v { bin.extend(e.seq.to_le_bytes()); bin.extend(e.ord.to_le_bytes()); }
                own_counts.push((k, v.len()));
            }
        }
        let mut sent_counts = Vec::with_capacity(sent_keys.len());
        for k in sent_keys {
            let v = self.read_sent(&k);
            if !v.is_empty() {
                for e in &v { bin.extend(e.seq.to_le_bytes()); bin.extend(e.ord.to_le_bytes()); }
                sent_counts.push((k, v.len()));
            }
        }
        Ok(ModelSave { lines: self.lines, next_ord: self.next_ord, all_len: all_v.len(), settings_count, meta, settings_bin, bin, own_counts, sent_counts })
    }
}

/// Pre-serialized model snapshot written to disk outside the `Model` lock (`ModelSave::write`).
pub struct ModelSave {
    pub lines: u32,
    next_ord: u32,
    all_len: usize,
    settings_count: usize,
    meta: Vec<u8>,
    settings_bin: Vec<u8>,
    bin: Vec<u8>,
    own_counts: Vec<(String, usize)>,
    sent_counts: Vec<(String, usize)>,
}
impl ModelSave {
    /// Fingerprint, checksum (zero-copy streaming FNV) and atomically write `ckpt/model.bin`.
    pub fn write(self, store: &Store) -> Result<bool> {
        self.write_to(store, &Model::path(store))
    }
    /// Fingerprint, checksum (zero-copy streaming FNV) and atomically write to an explicit path.
    pub fn write_to(self, store: &Store, path: &std::path::Path) -> Result<bool> {
        let sum = crate::ckpt::fnv_parts(&[&self.meta[..], &self.settings_bin[..], &self.bin[..]]);
        let header = serde_json::to_vec(&json!({
            "v": crate::ckpt::VERSION,
            "fmt": 2,
            "stamp": crate::ckpt::stamps::MODEL,
            "lines": self.lines,
            "fp": crate::ckpt::fingerprint(store, self.lines as usize),
            "next_ord": self.next_ord,
            "meta": self.meta.len(),
            "settings_len": self.settings_bin.len(),
            "settings_count": self.settings_count,
            "all": self.all_len,
            "own": self.own_counts.iter().map(|(k, n)| json!([k, n])).collect::<Vec<_>>(),
            "sent": self.sent_counts.iter().map(|(k, n)| json!([k, n])).collect::<Vec<_>>(),
            "sum": sum,
        }))?;
        crate::ckpt::write_atomic(path, &[&header, b"\n", &self.meta, &self.settings_bin, &self.bin])?;
        Ok(true)
    }
}

fn before_seq(v: &[Ent], s: u64) -> usize { v.partition_point(|e| (e.seq as u64) < s) }

impl Model {
    pub fn build(store: &Store) -> Result<Model> { Self::fold_from(Model::default(), store, |_, _| {}) }
    /// The checkpoint (ckpt/model.bin) when it is of this log, then only the lines past it; else the whole log.
    pub fn open(store: &Store) -> Result<Model> { Self::open_with(store, |_, _| {}) }
    pub fn open_with(store: &Store, consume: impl FnMut(usize, Vec<String>)) -> Result<Model> {
        // a checkpoint is only ever a shortcut: one that cannot be read, however badly, is one that is not there
        let from = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Self::load(store))).unwrap_or_else(|_| { eprintln!("model: the checkpoint broke its reader: folding the log"); None });
        if let Some(m) = from.as_ref() { crate::ckpt::saved("model", m.lines as usize); crate::startup::mark(&format!("model checkpoint loaded ({} lines)", m.lines)); }
        let loaded = from.is_some();
        let mut m = Self::fold_from(from.unwrap_or_default(), store, consume)?;
        // When folded cold on a large log (e.g. first start or format upgrade), persist fmt-2 `model.bin`
        // and reopen disk-backed so settings/all/own/sent leave anonymous heap immediately.
        if !loaded && store.len() > 20_000 && m.save(store).unwrap_or(false) {
            crate::ckpt::saved("model", m.lines as usize);
            if let Some(dm) = Self::load(store) {
                m = dm;
                crate::ckpt::trim_heap();
            }
        }
        if loaded && crate::ckpt::check_on() { let s = store.clone(); let a = m.digest(); std::thread::spawn(move || { if let Ok(b) = Self::build(&s) { crate::ckpt::check("model", a, b.digest()) } }); }
        Ok(m)
    }
    fn merged_settings(&self) -> BTreeMap<String, u32> {
        let mut m = self.disk.as_ref().map_or_else(BTreeMap::new, |d| d.all_settings());
        for (k, v) in &self.settings {
            match v {
                Some(seq) => { m.insert(k.clone(), *seq); }
                None => { m.remove(k); }
            }
        }
        m
    }
    fn merged_all(&self) -> Vec<u32> {
        let mut v = self.disk.as_ref().map_or_else(Vec::new, |d| d.all_vec());
        v.extend_from_slice(&self.all);
        v
    }
    fn read_own(&self, thread: &str) -> Vec<Ent> {
        let mut out = if !self.own_mat.contains(thread) {
            self.disk.as_ref().and_then(|d| d.own.get(thread).copied().map(|s| d.read_slice(s))).unwrap_or_default()
        } else {
            Vec::new()
        };
        if let Some(t) = self.own.get(thread) { out.extend_from_slice(t); }
        out
    }
    fn read_sent(&self, thread: &str) -> Vec<Ent> {
        let mut out = if !self.sent_mat.contains(thread) {
            self.disk.as_ref().and_then(|d| d.sent.get(thread).copied().map(|s| d.read_slice(s))).unwrap_or_default()
        } else {
            Vec::new()
        };
        if let Some(t) = self.sent.get(thread) { out.extend_from_slice(t); }
        out
    }
    fn own_keys_sorted(&self) -> Vec<String> {
        let mut ks: HashSet<String> = self.own.keys().cloned().collect();
        if let Some(d) = &self.disk { for k in d.own.keys() { ks.insert(k.to_string()); } }
        let mut v: Vec<String> = ks.into_iter().collect(); v.sort(); v
    }
    fn sent_keys_sorted(&self) -> Vec<String> {
        let mut ks: HashSet<String> = self.sent.keys().cloned().collect();
        if let Some(d) = &self.disk { for k in d.sent.keys() { ks.insert(k.to_string()); } }
        let mut v: Vec<String> = ks.into_iter().collect(); v.sort(); v
    }
    #[allow(dead_code)] // used by screen-audit via page_picks
    fn all_at(&self, i: usize) -> Option<u32> {
        let dlen = self.disk.as_ref().map_or(0, |d| d.all_len);
        if i < dlen { self.disk.as_ref()?.all_at(i) } else { self.all.get(i - dlen).copied() }
    }
    /// Everything the model holds, as JSON (the long lists as their lengths and a hash): for `ckpt::check`.
    pub fn digest(&self) -> Value {
        let h = |v: &[Ent]| { let mut b = Vec::with_capacity(v.len() * 8); for e in v { b.extend(e.seq.to_le_bytes()); b.extend(e.ord.to_le_bytes()); } crate::ckpt::fnv(&b) };
        let own_map: serde_json::Map<String, Value> = self.own_keys_sorted().into_iter().filter_map(|k| { let v = self.read_own(&k); (!v.is_empty()).then(|| (k, json!([v.len(), h(&v)]))) }).collect();
        let sent_map: serde_json::Map<String, Value> = self.sent_keys_sorted().into_iter().filter_map(|k| { let v = self.read_sent(&k); (!v.is_empty()).then(|| (k, json!([v.len(), h(&v)]))) }).collect();
        let all_v = self.merged_all();
        let all: Vec<u8> = all_v.iter().flat_map(|s| s.to_le_bytes()).collect();
        json!({"next_ord": self.next_ord, "lines": self.lines, "all": [all_v.len(), crate::ckpt::fnv(&all)], "own": Value::Object(own_map), "sent": Value::Object(sent_map), "threads": self.threads, "projects": self.projects, "settings": self.merged_settings()})
    }
    fn fold_from(mut m: Model, store: &Store, mut consume: impl FnMut(usize, Vec<String>)) -> Result<Model> {
        store.replay(m.lines as usize, store.len(), |a, lines| {
            for (i, l) in lines.iter().enumerate() { store.fold(a + i, l, |l| m.apply_line((a + i + 1) as u32, l)); }
            m.settle(store);
            consume(a, lines);
        })?;
        Ok(m)
    }
    fn path(store: &Store) -> std::path::PathBuf { crate::ckpt::dir(store.path()).join("model.bin") }
    /// Clone only the in-memory fields + `Arc<DiskModel>` under `model.read()` so all JSON serialization,
    /// settings merging, and `DiskModel` `pread` syscalls run completely outside the lock (`ModelSnapshot::into_save`).
    pub fn snapshot_for_save(&self, store_len: usize) -> Option<ModelSnapshot> {
        if self.lines as usize != store_len || !self.dead.is_empty() { return None } // a write is between the log and the model: the next round
        Some(ModelSnapshot {
            lines: self.lines,
            next_ord: self.next_ord,
            disk: self.disk.as_ref().map(std::sync::Arc::clone),
            all: self.all.clone(),
            folds: self.folds.clone(),
            own: self.own.clone(),
            sent: self.sent.clone(),
            own_mat: self.own_mat.clone(),
            sent_mat: self.sent_mat.clone(),
            threads: self.threads.clone(),
            projects: self.projects.clone(),
            settings: self.settings.clone(),
        })
    }
    /// Consume an owned `Model` into a `ModelSnapshot` with zero cloning (used by off-lock `advance_checkpoint`).
    fn into_snapshot_for_save(self, store_len: usize) -> Option<ModelSnapshot> {
        if self.lines as usize != store_len || !self.dead.is_empty() { return None }
        Some(ModelSnapshot {
            lines: self.lines,
            next_ord: self.next_ord,
            disk: self.disk,
            all: self.all,
            folds: self.folds,
            own: self.own,
            sent: self.sent,
            own_mat: self.own_mat,
            sent_mat: self.sent_mat,
            threads: self.threads,
            projects: self.projects,
            settings: self.settings,
        })
    }
    /// Advance `ckpt/model.bin` completely off-lock by loading the existing on-disk checkpoint,
    /// folding only the tail lines `loaded.lines .. target` in 4,096-line chunks, and writing
    /// atomically. Returns `Ok(true)` if a checkpoint was advanced and written, or `Ok(false)`
    /// if no valid checkpoint exists on disk (cold seed fallback) or it is already at `target`.
    pub fn advance_checkpoint(store: &Store, target_lines: usize) -> Result<bool> {
        Self::advance_checkpoint_to(store, &Self::path(store), target_lines)
    }
    pub fn advance_checkpoint_to(store: &Store, path: &std::path::Path, target_lines: usize) -> Result<bool> {
        let Some(mut m) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Self::load_from(store, path)))
            .ok()
            .flatten()
        else {
            return Ok(false);
        };
        let target = target_lines.min(store.len());
        if m.lines as usize >= target {
            return Ok(false);
        }
        let mut pos = m.lines as usize;
        while pos < target {
            let end = (pos + 4096).min(target);
            let lines = store.range(pos, end)?;
            for (i, l) in lines.iter().enumerate() {
                let at = pos + i;
                store.fold(at, l, |l| m.apply_line((at + 1) as u32, l));
            }
            m.settle(store);
            pos = end;
        }
        m.lines = target as u32;
        match m.into_snapshot_for_save(target) {
            Some(snap) => snap.into_save()?.write_to(store, path),
            None => Ok(false),
        }
    }
    /// Snapshot and materialize the model's bytes so fingerprinting, hashing and disk I/O run via `ModelSave::write`.
    pub fn prepare_save(&self, store_len: usize) -> Result<Option<ModelSave>> {
        self.snapshot_for_save(store_len).map(ModelSnapshot::into_save).transpose()
    }
    /// File (fmt 2): a JSON header line, `meta` bytes of JSON (threads, projects), binary sorted `settings`,
    /// `all` as u32 LE, then every own and sent entry as (seq, ord) u32 LE pairs, in the header's order.
    pub fn save(&self, store: &Store) -> Result<bool> {
        match self.prepare_save(store.len())? { Some(snap) => snap.write(store), None => Ok(false) }
    }
    pub fn save_to(&self, store: &Store, path: &std::path::Path) -> Result<bool> {
        match self.prepare_save(store.len())? { Some(snap) => snap.write_to(store, path), None => Ok(false) }
    }
    fn load(store: &Store) -> Option<Model> {
        Self::load_from(store, &Self::path(store))
    }
    pub fn load_from(store: &Store, path: &std::path::Path) -> Option<Model> {
        let file = File::open(path).ok()?;
        let flen = file.metadata().ok()?.len();
        // Header can list thousands of threads (`own`/`sent` counts), so read up to 2 MB to find the first '\n'.
        let hprobe = flen.min(2 * 1024 * 1024) as usize;
        let mut hbuf = vec![0u8; hprobe];
        file.read_exact_at(&mut hbuf, 0).ok()?;
        let nl = hbuf.iter().position(|b| *b == b'\n')?;
        let h: Value = serde_json::from_slice(&hbuf[..nl]).ok()?;
        if h["v"].as_u64()? != crate::ckpt::VERSION || h["fmt"].as_u64() != Some(2) || h["stamp"].as_u64() != Some(crate::ckpt::stamps::MODEL) { return None }
        let lines = h["lines"].as_u64()? as usize;
        if lines > store.len() || h["fp"].as_u64()? != crate::ckpt::fingerprint(store, lines) { return None }
        let (meta_len, settings_len, settings_count, all_len) = (
            h["meta"].as_u64()? as usize,
            h["settings_len"].as_u64()? as usize,
            h["settings_count"].as_u64()? as usize,
            h["all"].as_u64()? as usize,
        );
        let meta_off = (nl + 1) as u64;
        // Streaming FNV-1a verification without loading the entire checkpoint into RAM.
        if let Some(sum) = h["sum"].as_u64() {
            let mut hash = 0xcbf29ce484222325u64;
            let mut pos = meta_off;
            let mut chunk = vec![0u8; 256 * 1024];
            while pos < flen {
                let want = ((flen - pos) as usize).min(chunk.len());
                file.read_exact_at(&mut chunk[..want], pos).ok()?;
                for &b in &chunk[..want] { hash ^= b as u64; hash = hash.wrapping_mul(0x100000001b3); }
                pos += want as u64;
            }
            if hash != sum { return None }
        }
        let mut mbuf = vec![0u8; meta_len];
        file.read_exact_at(&mut mbuf, meta_off).ok()?;
        #[derive(Deserialize)] struct Meta { threads: HashMap<String, ThreadMeta>, projects: HashMap<String, ProjectMeta>, folds: HashMap<String, Vec<u32>> }
        let mut meta: Meta = serde_json::from_slice(&mbuf).ok()?;
        meta.threads.shrink_to_fit();
        meta.projects.shrink_to_fit();
        drop(mbuf);

        // Build 1-in-64 sparse index over sorted binary settings section (~150 KB in RAM for 160k keys).
        let settings_off = meta_off + meta_len as u64;
        let settings_end = settings_off + settings_len as u64;
        let mut settings_idx: Vec<(Box<str>, u64)> = Vec::with_capacity(settings_count / SETTINGS_STRIDE + 1);
        if settings_len > 0 {
            let mut sbuf = vec![0u8; settings_len];
            file.read_exact_at(&mut sbuf, settings_off).ok()?;
            let mut p = 0usize;
            let mut i = 0usize;
            while p + 6 <= sbuf.len() {
                let rec_off = settings_off + p as u64;
                let klen = u16::from_le_bytes([sbuf[p], sbuf[p + 1]]) as usize;
                p += 2;
                if p + klen + 4 > sbuf.len() { return None }
                if i % SETTINGS_STRIDE == 0 {
                    let k = std::str::from_utf8(&sbuf[p..p + klen]).ok()?;
                    settings_idx.push((k.into(), rec_off));
                }
                p += klen + 4;
                i += 1;
            }
            if p != sbuf.len() || i != settings_count { return None }
            settings_idx.shrink_to_fit();
        }

        let all_off = settings_end;
        let mut at = all_off.checked_add((all_len as u64).checked_mul(4)?)?;
        let mut read_index = |list: &Value| -> Option<HashMap<Box<str>, DiskSlice>> {
            let arr = list.as_array()?;
            let mut out = HashMap::with_capacity(arr.len());
            let mut last_b = [0u8; 4];
            for pair in arr {
                let (name, n) = (pair[0].as_str()?, pair[1].as_u64()? as usize);
                let bytes = (n as u64).checked_mul(8)?;
                if at.checked_add(bytes)? > flen { return None }
                let last_seq = if n > 0 {
                    file.read_exact_at(&mut last_b, at + ((n - 1) as u64) * 8).ok()?;
                    u32::from_le_bytes(last_b)
                } else { 0 };
                out.insert(name.into(), DiskSlice { off: at, len: n as u32, last_seq });
                at += bytes;
            }
            out.shrink_to_fit();
            Some(out)
        };
        let (own, sent) = (read_index(&h["own"])?, read_index(&h["sent"])?);
        if at != flen { return None }
        let disk = DiskModel { file, settings_off, settings_end, settings_count, settings_idx, all_off, all_len, own, sent };
        let mut model = Model {
            next_ord: h["next_ord"].as_u64()? as u32,
            lines: lines as u32,
            disk: Some(std::sync::Arc::new(disk)),
            all: vec![],
            own: HashMap::new(),
            sent: HashMap::new(),
            own_mat: HashSet::new(),
            sent_mat: HashSet::new(),
            folds: meta.folds,
            threads: meta.threads,
            active_turns: HashSet::new(),
            active_worktrees: HashMap::new(),
            membership_seq: 0,
            threads_by_project: HashMap::new(),
            pending_threads: HashSet::new(),
            non_deleted_non_mail_project_count: 0,
            project_non_deleted_non_mail_count: HashMap::new(),
            non_deleted_mailcoord_project_threads: HashSet::new(),
            recent_activity: BTreeSet::new(),
            non_deleted_project_activity: BTreeSet::new(),
            projectless_provider_counts: HashMap::new(),
            projects: meta.projects,
            share_roots_rev: next_share_roots_rev(),
            settings: BTreeMap::new(),
            dead: vec![],
        };
        model.rebuild_secondary_indexes();
        Some(model)
    }
    #[inline]
    fn norm_provider(p: &str) -> &str {
        if p.is_empty() { "claude" } else { p }
    }
    #[inline]
    fn inc_projectless_provider(&mut self, prov: &str) {
        let k = Self::norm_provider(prov);
        if let Some(n) = self.projectless_provider_counts.get_mut(k) {
            *n += 1;
        } else {
            self.projectless_provider_counts.insert(k.to_string(), 1);
        }
    }
    #[inline]
    fn dec_projectless_provider(&mut self, prov: &str) {
        let k = Self::norm_provider(prov);
        if let Some(n) = self.projectless_provider_counts.get_mut(k) {
            if *n <= 1 {
                self.projectless_provider_counts.remove(k);
            } else {
                *n -= 1;
            }
        }
    }
    /// Rebuild all purely in-memory secondary indexes from `self.threads` in a single O(N) pass.
    pub fn rebuild_secondary_indexes(&mut self) {
        self.active_turns.clear();
        self.active_worktrees.clear();
        self.threads_by_project.clear();
        self.pending_threads.clear();
        self.non_deleted_non_mail_project_count = 0;
        self.project_non_deleted_non_mail_count.clear();
        self.non_deleted_mailcoord_project_threads.clear();
        self.recent_activity.clear();
        self.non_deleted_project_activity.clear();
        self.projectless_provider_counts.clear();
        for (id, th) in &self.threads {
            if th.deleted {
                continue;
            }
            if th.turn == "running" || th.turn == "failed" {
                self.active_turns.insert(id.clone());
            }
            if !th.worktree.is_empty() {
                *self.active_worktrees.entry(th.worktree.clone()).or_insert(0) += 1;
            }
            if !th.project.is_empty() {
                self.threads_by_project
                    .entry(th.project.clone())
                    .or_default()
                    .insert_with_activity(id.clone(), th.activity);
                self.non_deleted_project_activity
                    .insert((std::cmp::Reverse(th.activity), id.clone()));
                if !crate::state::is_mail_run_id(id) {
                    self.non_deleted_non_mail_project_count += 1;
                    *self.project_non_deleted_non_mail_count.entry(th.project.clone()).or_insert(0) += 1;
                }
                if id.starts_with("mailcoord-") {
                    self.non_deleted_mailcoord_project_threads.insert(id.clone());
                }
            } else {
                let k = Self::norm_provider(&th.provider);
                if let Some(n) = self.projectless_provider_counts.get_mut(k) {
                    *n += 1;
                } else {
                    self.projectless_provider_counts.insert(k.to_string(), 1);
                }
            }
            if th.pending > 0 {
                self.pending_threads.insert(id.clone());
            }
            if !th.archived && th.activity > 0 {
                self.recent_activity.insert((th.activity, id.clone()));
            }
        }
    }
    #[inline]
    fn index_thread_secondary(&mut self, id: &str, th: &ThreadMeta) {
        if th.deleted {
            return;
        }
        if !th.project.is_empty() {
            self.threads_by_project
                .entry(th.project.clone())
                .or_default()
                .insert_with_activity(id.to_string(), th.activity);
            self.non_deleted_project_activity
                .insert((std::cmp::Reverse(th.activity), id.to_string()));
            if !crate::state::is_mail_run_id(id) {
                self.non_deleted_non_mail_project_count += 1;
                *self.project_non_deleted_non_mail_count.entry(th.project.clone()).or_insert(0) += 1;
            }
            if id.starts_with("mailcoord-") {
                self.non_deleted_mailcoord_project_threads.insert(id.to_string());
            }
        } else {
            self.inc_projectless_provider(&th.provider);
        }
        if th.pending > 0 {
            self.pending_threads.insert(id.to_string());
        }
        if !th.archived && th.activity > 0 {
            self.recent_activity.insert((th.activity, id.to_string()));
        }
    }
    #[inline]
    fn unindex_thread_secondary(&mut self, id: &str, th: &ThreadMeta) {
        if th.deleted {
            return;
        }
        if !th.project.is_empty() {
            if let Some(bucket) = self.threads_by_project.get_mut(&th.project) {
                bucket.remove_with_activity(id, th.activity);
                if bucket.is_empty() {
                    self.threads_by_project.remove(&th.project);
                }
            }
            self.non_deleted_project_activity
                .remove(&(std::cmp::Reverse(th.activity), id.to_string()));
            if !crate::state::is_mail_run_id(id) {
                self.non_deleted_non_mail_project_count =
                    self.non_deleted_non_mail_project_count.saturating_sub(1);
                if let Some(n) = self.project_non_deleted_non_mail_count.get_mut(&th.project) {
                    if *n <= 1 {
                        self.project_non_deleted_non_mail_count.remove(&th.project);
                    } else {
                        *n -= 1;
                    }
                }
            }
            if id.starts_with("mailcoord-") {
                self.non_deleted_mailcoord_project_threads.remove(id);
            }
        } else {
            self.dec_projectless_provider(&th.provider);
        }
        if th.pending > 0 {
            self.pending_threads.remove(id);
        }
        if !th.archived && th.activity > 0 {
            self.recent_activity.remove(&(th.activity, id.to_string()));
        }
    }
    #[inline]
    fn update_recent_activity(&mut self, id: &str, old_act: u64, new_act: u64, deleted: bool, archived: bool, project: &str) {
        if deleted || old_act == new_act {
            return;
        }
        if !archived {
            if old_act > 0 {
                self.recent_activity.remove(&(old_act, id.to_string()));
            }
            if new_act > 0 {
                self.recent_activity.insert((new_act, id.to_string()));
            }
        }
        if !project.is_empty() {
            self.non_deleted_project_activity
                .remove(&(std::cmp::Reverse(old_act), id.to_string()));
            self.non_deleted_project_activity
                .insert((std::cmp::Reverse(new_act), id.to_string()));
            if let Some(bucket) = self.threads_by_project.get_mut(project) {
                bucket.update_activity(id, old_act, new_act);
            }
        }
    }
    #[cfg(test)]
    pub fn assert_secondary_indexes_consistent(&self) {
        let mut exp_active_turns: HashSet<String> = HashSet::new();
        let mut exp_active_worktrees: HashMap<String, usize> = HashMap::new();
        let mut exp_by_project: HashMap<String, HashSet<String>> = HashMap::new();
        let mut exp_by_project_act: HashMap<String, BTreeSet<(std::cmp::Reverse<u64>, String)>> = HashMap::new();
        let mut exp_pending: HashSet<String> = HashSet::new();
        let mut exp_non_mail_proj_count: usize = 0;
        let mut exp_proj_non_mail_count: HashMap<String, usize> = HashMap::new();
        let mut exp_mailcoord_proj: HashSet<String> = HashSet::new();
        let mut exp_recent: BTreeSet<(u64, String)> = BTreeSet::new();
        let mut exp_proj_act: BTreeSet<(std::cmp::Reverse<u64>, String)> = BTreeSet::new();
        let mut exp_projectless_provs: HashMap<String, usize> = HashMap::new();
        for (id, th) in &self.threads {
            if th.deleted {
                continue;
            }
            if th.turn == "running" || th.turn == "failed" {
                exp_active_turns.insert(id.clone());
            }
            if !th.worktree.is_empty() {
                *exp_active_worktrees.entry(th.worktree.clone()).or_insert(0) += 1;
            }
            if !th.project.is_empty() {
                exp_by_project.entry(th.project.clone()).or_default().insert(id.clone());
                exp_by_project_act
                    .entry(th.project.clone())
                    .or_default()
                    .insert((std::cmp::Reverse(th.activity), id.clone()));
                exp_proj_act.insert((std::cmp::Reverse(th.activity), id.clone()));
                if !crate::state::is_mail_run_id(id) {
                    exp_non_mail_proj_count += 1;
                    *exp_proj_non_mail_count.entry(th.project.clone()).or_insert(0) += 1;
                }
                if id.starts_with("mailcoord-") {
                    exp_mailcoord_proj.insert(id.clone());
                }
            } else {
                *exp_projectless_provs.entry(Self::norm_provider(&th.provider).to_string()).or_insert(0) += 1;
            }
            if th.pending > 0 {
                exp_pending.insert(id.clone());
            }
            if !th.archived && th.activity > 0 {
                exp_recent.insert((th.activity, id.clone()));
            }
        }
        assert!(
            self.threads_by_project.values().all(|s| !s.is_empty()),
            "threads_by_project must not retain empty buckets"
        );
        for (pid, bucket) in &self.threads_by_project {
            assert_eq!(bucket.ids.len(), bucket.pos.len(), "bucket pos len mismatch for {pid}");
            assert_eq!(bucket.ids.len(), bucket.by_activity.len(), "bucket by_activity len mismatch for {pid}");
            assert_eq!(Some(&bucket.by_activity), exp_by_project_act.get(pid), "bucket by_activity mismatch for {pid}");
            for (id, &idx) in &bucket.pos {
                assert_eq!(bucket.ids.get(idx), Some(id), "bucket pos index mismatch for {pid}/{id}");
            }
        }
        let actual_by_project: HashMap<String, HashSet<String>> = self
            .threads_by_project
            .iter()
            .map(|(k, b)| (k.clone(), b.iter().cloned().collect()))
            .collect();
        assert_eq!(self.active_turns, exp_active_turns, "active_turns mismatch");
        assert_eq!(self.active_worktrees, exp_active_worktrees, "active_worktrees mismatch");
        assert_eq!(actual_by_project, exp_by_project, "threads_by_project mismatch");
        assert_eq!(self.pending_threads, exp_pending, "pending_threads mismatch");
        assert_eq!(
            self.non_deleted_non_mail_project_count,
            exp_non_mail_proj_count,
            "non_deleted_non_mail_project_count mismatch"
        );
        assert!(
            self.project_non_deleted_non_mail_count.values().all(|&n| n > 0),
            "project_non_deleted_non_mail_count must not retain zero entries"
        );
        assert_eq!(
            self.project_non_deleted_non_mail_count,
            exp_proj_non_mail_count,
            "project_non_deleted_non_mail_count mismatch"
        );
        assert_eq!(
            self.non_deleted_mailcoord_project_threads,
            exp_mailcoord_proj,
            "non_deleted_mailcoord_project_threads mismatch"
        );
        assert_eq!(self.recent_activity, exp_recent, "recent_activity mismatch");
        assert_eq!(
            self.non_deleted_project_activity,
            exp_proj_act,
            "non_deleted_project_activity mismatch"
        );
        assert!(
            self.projectless_provider_counts.values().all(|&n| n > 0),
            "projectless_provider_counts must not retain zero entries"
        );
        assert_eq!(
            self.projectless_provider_counts,
            exp_projectless_provs,
            "projectless_provider_counts mismatch"
        );
    }
    #[inline]
    fn inc_worktree(&mut self, wt: &str) {
        if !wt.is_empty() {
            *self.active_worktrees.entry(wt.to_string()).or_insert(0) += 1;
        }
    }
    #[inline]
    fn dec_worktree(&mut self, wt: &str) {
        if !wt.is_empty() {
            if let Some(n) = self.active_worktrees.get_mut(wt) {
                if *n <= 1 {
                    self.active_worktrees.remove(wt);
                } else {
                    *n -= 1;
                }
            }
        }
    }
    pub fn apply_line(&mut self, seq: u32, line: &str) { self.lines = self.lines.max(seq); if let Ok(e) = serde_json::from_str::<Ev>(line) { self.apply(seq, &e) } }

    fn apply(&mut self, seq: u32, e: &Ev) {
        let t = |o: &Option<Cow<str>>| o.as_deref().unwrap_or("").to_string();
        let (thread, id) = match &*e.t {
            "MessagePosted" => (t(&e.thread), t(&e.msg)),
            "ActivityLogged" => (t(&e.thread), t(&e.act)),
            "Reminded" => (t(&e.thread), format!("remind:{}:{}", t(&e.id), e.at.unwrap_or(0))),
            "SettingSet" => {
                let k = t(&e.key);
                if e.value.as_deref().unwrap_or("").is_empty() {
                    if self.disk.is_some() { self.settings.insert(k, None); } else { self.settings.remove(&k); }
                } else {
                    self.settings.insert(k, Some(seq));
                }
                return;
            }
            "ProjectCreated" => {
                self.projects.insert(t(&e.id), ProjectMeta { title: t(&e.title), root: t(&e.root), removed: false });
                self.share_roots_rev = next_share_roots_rev();
                return;
            }
            "ProjectRemoved" => {
                if let Some(p) = self.projects.get_mut(&t(&e.id)) {
                    if !p.removed {
                        p.removed = true;
                        self.share_roots_rev = next_share_roots_rev();
                    }
                }
                return;
            }
            "ThreadCreated" => {
                let th_id = t(&e.id);
                let wt = t(&e.worktree);
                self.active_turns.remove(&th_id);
                let new_th = ThreadMeta {
                    project: t(&e.project),
                    title: t(&e.title),
                    env: t(&e.env),
                    branch: t(&e.branch),
                    worktree: wt.clone(),
                    provider: t(&e.provider),
                    model: t(&e.model),
                    turn: "idle".into(),
                    created: e.at.unwrap_or(0),
                    activity: e.at.unwrap_or(0),
                    ..Default::default()
                };
                self.membership_seq = seq;
                let old = self.threads.insert(th_id.clone(), new_th);
                let mut wt_changed = !wt.is_empty();
                if let Some(prev) = old {
                    self.unindex_thread_secondary(&th_id, &prev);
                    if !prev.deleted && !prev.worktree.is_empty() {
                        self.dec_worktree(&prev.worktree);
                        wt_changed = true;
                    }
                }
                if let Some(cur) = self.threads.get(&th_id).cloned() {
                    self.index_thread_secondary(&th_id, &cur);
                }
                self.inc_worktree(&wt);
                if wt_changed {
                    self.share_roots_rev = next_share_roots_rev();
                }
                return;
            }
            "ThreadRenamed" => { if let Some(th) = self.threads.get_mut(&t(&e.id)) { th.title = t(&e.title) } return }
            "ThreadProjectSet" => {
                let th_id = t(&e.id);
                let new_proj = t(&e.project);
                let change = if let Some(th) = self.threads.get_mut(&th_id) {
                    let old_proj = std::mem::replace(&mut th.project, new_proj.clone());
                    th.env = "local".into();
                    th.branch.clear();
                    let old_wt = if !th.worktree.is_empty() {
                        Some(std::mem::take(&mut th.worktree))
                    } else {
                        None
                    };
                    let prov_needed = (old_proj.is_empty() != new_proj.is_empty()).then(|| th.provider.clone());
                    Some((old_proj, old_wt, !th.deleted, th.activity, prov_needed))
                } else {
                    None
                };
                if let Some((old_proj, old_wt, is_live, act, prov_needed)) = change {
                    if is_live && old_proj != new_proj {
                        self.membership_seq = seq;
                        let is_mail = crate::state::is_mail_run_id(&th_id);
                        if !old_proj.is_empty() {
                            if let Some(bucket) = self.threads_by_project.get_mut(&old_proj) {
                                bucket.remove_with_activity(&th_id, act);
                                if bucket.is_empty() {
                                    self.threads_by_project.remove(&old_proj);
                                }
                            }
                            if !is_mail {
                                if let Some(n) = self.project_non_deleted_non_mail_count.get_mut(&old_proj) {
                                    if *n <= 1 {
                                        self.project_non_deleted_non_mail_count.remove(&old_proj);
                                    } else {
                                        *n -= 1;
                                    }
                                }
                            }
                        }
                        if !new_proj.is_empty() {
                            self.threads_by_project
                                .entry(new_proj.clone())
                                .or_default()
                                .insert_with_activity(th_id.clone(), act);
                            if !is_mail {
                                *self.project_non_deleted_non_mail_count.entry(new_proj.clone()).or_insert(0) += 1;
                            }
                        }
                        let had_proj = !old_proj.is_empty();
                        let has_proj = !new_proj.is_empty();
                        if had_proj != has_proj {
                            if let Some(prov) = prov_needed {
                                if has_proj {
                                    self.dec_projectless_provider(&prov);
                                } else {
                                    self.inc_projectless_provider(&prov);
                                }
                            }
                            if has_proj {
                                self.non_deleted_project_activity
                                    .insert((std::cmp::Reverse(act), th_id.clone()));
                            } else {
                                self.non_deleted_project_activity
                                    .remove(&(std::cmp::Reverse(act), th_id.clone()));
                            }
                            if !is_mail {
                                if has_proj {
                                    self.non_deleted_non_mail_project_count += 1;
                                } else {
                                    self.non_deleted_non_mail_project_count =
                                        self.non_deleted_non_mail_project_count.saturating_sub(1);
                                }
                            }
                            if th_id.starts_with("mailcoord-") {
                                if has_proj {
                                    self.non_deleted_mailcoord_project_threads.insert(th_id);
                                } else {
                                    self.non_deleted_mailcoord_project_threads.remove(&th_id);
                                }
                            }
                        }
                    }
                    if let Some(old_wt) = old_wt {
                        if is_live {
                            self.dec_worktree(&old_wt);
                        }
                        self.share_roots_rev = next_share_roots_rev();
                    }
                }
                return;
            }
            "TurnChanged" => {
                let th_id = t(&e.thread);
                let act_change = if let Some(th) = self.threads.get_mut(&th_id) {
                    let old_act = th.activity;
                    th.turn = t(&e.state);
                    th.activity = e.at.unwrap_or(th.activity);
                    th.turn_seq = seq;
                    if !th.deleted && (th.turn == "running" || th.turn == "failed") {
                        self.active_turns.insert(th_id.clone());
                    } else {
                        self.active_turns.remove(&th_id);
                    }
                    Some((old_act, th.activity, th.deleted, th.archived, th.project.clone()))
                } else {
                    None
                };
                if let Some((old_act, new_act, deleted, archived, project)) = act_change {
                    self.update_recent_activity(&th_id, old_act, new_act, deleted, archived, &project);
                }
                return;
            }
            "PendingChanged" => {
                let th_id = t(&e.thread);
                if let Some(th) = self.threads.get_mut(&th_id) {
                    th.pending = e.count.unwrap_or(0);
                    if !th.deleted {
                        if th.pending > 0 {
                            self.pending_threads.insert(th_id);
                        } else {
                            self.pending_threads.remove(&th_id);
                        }
                    }
                }
                return;
            }
            "SessionSet" => { if let Some(th) = self.threads.get_mut(&t(&e.id)) { th.session = t(&e.session) } return }
            "WorktreeSet" => {
                let wt_change = if let Some(th) = self.threads.get_mut(&t(&e.id)) {
                    let wt = t(&e.worktree);
                    th.branch = t(&e.branch);
                    if th.worktree != wt {
                        let old = std::mem::replace(&mut th.worktree, wt.clone());
                        Some((old, wt, !th.deleted))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((old_wt, new_wt, is_live)) = wt_change {
                    if is_live {
                        self.dec_worktree(&old_wt);
                        self.inc_worktree(&new_wt);
                    }
                    self.share_roots_rev = next_share_roots_rev();
                }
                return;
            }
            "ProviderSet" => {
                let prov_change = if let Some(th) = self.threads.get_mut(&t(&e.id)) {
                    let new_prov = t(&e.provider);
                    let old_prov = std::mem::replace(&mut th.provider, new_prov.clone());
                    th.model = t(&e.model);
                    (!th.deleted && th.project.is_empty()).then_some((old_prov, new_prov))
                } else {
                    None
                };
                if let Some((old_prov, new_prov)) = prov_change {
                    if Self::norm_provider(&old_prov) != Self::norm_provider(&new_prov) {
                        self.dec_projectless_provider(&old_prov);
                        self.inc_projectless_provider(&new_prov);
                    }
                }
                return;
            }
            // an archive is read as a settle (state/mod.rs says why): the thread stays listed
            "ThreadArchived" => return,
            "ThreadDeleted" => {
                let th_id = t(&e.id);
                let prev_live = if let Some(th) = self.threads.get_mut(&th_id) {
                    if !th.deleted {
                        let snap = th.clone();
                        th.deleted = true;
                        self.active_turns.remove(&th_id);
                        Some(snap)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(snap) = prev_live {
                    self.membership_seq = seq;
                    self.unindex_thread_secondary(&th_id, &snap);
                    if !snap.worktree.is_empty() {
                        self.dec_worktree(&snap.worktree);
                        self.share_roots_rev = next_share_roots_rev();
                    }
                }
                return;
            }
            // a message the person deleted (session/msgdel.rs): its entries leave the thread's pages at `settle`
            "MessageDeleted" => { let (th, msg) = (t(&e.thread), t(&e.msg)); if !th.is_empty() && !msg.is_empty() { self.dead.push((th, msg, seq)) } return }
            _ => return,
        };
        let is_user_msg = &*e.t == "MessagePosted" && e.role.as_deref() == Some("user");
        let is_assistant_msg = &*e.t == "MessagePosted"
            && e.role.as_deref() == Some("assistant")
            && e.text.as_deref().is_some_and(|s| !s.chars().all(|c| matches!(c, ' ' | '\n' | '\r' | '\t')));
        let act_change = if let Some(th) = self.threads.get_mut(&thread) {
            let old_act = th.activity;
            th.activity = e.at.unwrap_or(th.activity); th.last_entry = id.clone();
            if is_user_msg {
                th.last_user_msg = id.clone();
                push_recent_seq(&mut th.recent_user_seqs, seq);
            } else if is_assistant_msg {
                push_recent_seq(&mut th.recent_assistant_seqs, seq);
            }
            Some((old_act, th.activity, th.deleted, th.archived, th.project.clone()))
        } else {
            None
        };
        if let Some((old_act, new_act, deleted, archived, project)) = act_change {
            self.update_recent_activity(&thread, old_act, new_act, deleted, archived, &project);
        }
        self.next_ord += 1;
        let ent = Ent { seq, ord: self.next_ord };
        self.all.push(seq);
        let from = link_from(&id).to_string();
        let folded = e.t == "ActivityLogged" && fold_member(e.tone.as_deref().unwrap_or(""), e.kind.as_deref().unwrap_or(""));
        if folded { self.folds.entry(thread.clone()).or_default().push(ent.ord); }
        self.own.entry(thread.clone()).or_default().push(ent);
        if !from.is_empty() && from != thread {
            if is_user_msg {
                if let Some(fth) = self.threads.get_mut(&from) {
                    push_recent_seq(&mut fth.recent_user_seqs, seq);
                }
            } else if is_assistant_msg {
                if let Some(fth) = self.threads.get_mut(&from) {
                    push_recent_seq(&mut fth.recent_assistant_seqs, seq);
                }
            }
            if folded { self.folds.entry(from.clone()).or_default().push(ent.ord); }
            self.sent.entry(from).or_default().push(ent);
        }
    }

    /// Takes every waiting `MessageDeleted` out of the indexes: the thread's `MessagePosted` lines of that id logged before the delete (a message
    /// posted again under the same id afterwards is a new message and stays). Ordinals are never reused or renumbered, so the cursors and counts of
    /// pages already handed out stay right; the lines stay in the log (events are never rewritten), only no page, tail or context holds them.
    /// Call it after applying lines, with the store those lines are in.
    pub fn settle(&mut self, store: &Store) {
        if self.dead.is_empty() { return }
        for (thread, msg, at) in std::mem::take(&mut self.dead) {
            let needle = serde_json::to_string(&msg).unwrap_or_default();
            let is = |seq: u32| -> bool {
                let Ok(l) = store.get(seq as usize - 1) else { return false };
                if !l.contains(&needle) { return false }
                serde_json::from_str::<Ev>(&l).map_or(false, |v| &*v.t == "MessagePosted" && v.msg.as_deref() == Some(msg.as_str()))
            };
            let own_all = self.read_own(&thread);
            let gone: Vec<u32> = own_all.iter().take_while(|e| e.seq < at).filter(|e| is(e.seq)).map(|e| e.seq).collect();
            if gone.is_empty() { continue }
            let mut own_kept = own_all;
            own_kept.retain(|e| !gone.contains(&e.seq));
            self.own_mat.insert(thread.clone());
            self.own.insert(thread.clone(), own_kept);
            if let Some(th) = self.threads.get_mut(&thread) {
                th.recent_user_seqs.retain(|s| !gone.contains(s));
                th.recent_assistant_seqs.retain(|s| !gone.contains(s));
            }
            let from = link_from(&msg);
            if !from.is_empty() && from != thread {
                let mut sent_kept = self.read_sent(from);
                sent_kept.retain(|e| !gone.contains(&e.seq));
                self.sent_mat.insert(from.to_string());
                self.sent.insert(from.to_string(), sent_kept);
                if let Some(fth) = self.threads.get_mut(from) {
                    fth.recent_user_seqs.retain(|s| !gone.contains(s));
                    fth.recent_assistant_seqs.retain(|s| !gone.contains(s));
                }
            }
            // the thread's newest entry and the person's newest message, when the deleted one was either
            let (was_last, was_user) = self.threads.get(&thread).map_or((false, false), |th| (th.last_entry == msg, th.last_user_msg == msg));
            if was_last || was_user {
                let own = self.own.get(&thread).map(Vec::as_slice).unwrap_or(&[]);
                let id_of = |seq: u32| -> String { store.get(seq as usize - 1).ok().and_then(|l| serde_json::from_str::<Ev>(&l).ok().map(|v| match &*v.t {
                    "MessagePosted" => v.msg.as_deref().unwrap_or("").to_string(), "ActivityLogged" => v.act.as_deref().unwrap_or("").to_string(),
                    _ => format!("remind:{}:{}", v.id.as_deref().unwrap_or(""), v.at.unwrap_or(0)) })).unwrap_or_default() };
                let last = if was_last { Some(own.last().map_or(String::new(), |e| id_of(e.seq))) } else { None };
                let user = if was_user { Some(own.iter().rev().find(|e| store.get(e.seq as usize - 1).ok().map_or(false, |l| serde_json::from_str::<Ev>(&l).map_or(false, |v| &*v.t == "MessagePosted" && v.role.as_deref() == Some("user")))).map_or(String::new(), |e| id_of(e.seq))) } else { None };
                if let Some(th) = self.threads.get_mut(&thread) { if let Some(l) = last { th.last_entry = l } if let Some(u) = user { th.last_user_msg = u } }
            }
        }
    }
    /// Hydrate `message_lines` from pre-snapshotted `ents` without holding the `Model` lock.
    pub fn hydrate_message_lines(store: &Store, ents: &[Ent], msg: &str) -> Vec<(u32, String)> {
        let needle = serde_json::to_string(msg).unwrap_or_default();
        ents.iter().filter_map(|e| {
            let l = store.get(e.seq as usize - 1).ok()?; if !l.contains(&needle) { return None }
            let v = serde_json::from_str::<Ev>(&l).ok()?;
            (&*v.t == "MessagePosted" && v.msg.as_deref() == Some(msg)).then(|| (e.seq, v.role.as_deref().unwrap_or("").to_string()))
        }).collect()
    }
    /// Pure in-memory pre-check for `has_recent_message`.
    /// Returns `None` when `msg` already matched `last_user_msg` in O(1), or `Some(ents)` (newest-first, up to 128)
    /// to pass to `Model::hydrate_has_recent_message(store, &ents, msg)` outside the `Model` lock.
    #[cfg(test)]
    pub fn recent_message_ents(&self, thread: &str, msg: &str) -> Option<Vec<Ent>> {
        if msg.is_empty() { return Some(Vec::new()); }
        if self.threads.get(thread).is_some_and(|t| t.last_user_msg == msg) { return None; }
        Some(self.tail_ents(thread, 128))
    }
    /// Hydrate `has_recent_message` from `ents` (from `recent_message_ents`) without holding the `Model` lock.
    pub fn hydrate_has_recent_message(store: &Store, ents: &[Ent], msg: &str) -> bool {
        if msg.is_empty() || ents.is_empty() { return false; }
        let needle = serde_json::to_string(msg).unwrap_or_default();
        ents.iter().any(|e| {
            let Ok(l) = store.get(e.seq as usize - 1) else { return false };
            if !l.contains(&needle) { return false; }
            serde_json::from_str::<Ev>(&l).ok().is_some_and(|v| &*v.t == "MessagePosted" && v.msg.as_deref() == Some(msg))
        })
    }
    /// Whether `thread` already has a persisted `MessagePosted` with id `msg` among its recent entries.
    /// Guarantees idempotent client retries (`turn.start` / `message.send`) even across a hub restart.
    #[cfg(test)]
    pub fn has_recent_message(&self, store: &Store, thread: &str, msg: &str) -> bool {
        if msg.is_empty() { return false; }
        match self.recent_message_ents(thread, msg) {
            None => true,
            Some(ents) => Self::hydrate_has_recent_message(store, &ents, msg),
        }
    }

    /// Hydrate a single entry without holding the `Model` lock.
    pub fn hydrate_row(store: &Store, ent: Ent, cut: bool) -> Result<Row> {
        if let Some(cached) = store.cached_row(ent.seq, cut) {
            let mut r = (*cached).clone();
            r.ord = ent.ord as u64;
            return Ok(r);
        }
        let line = store.get(ent.seq as usize - 1)?;
        let row = parse_row(ent, &line, cut)?;
        store.cache_row(ent.seq, cut, &row);
        Ok(row)
    }


    /// Pure O(1) in-memory stamp of a thread's `own` and `sent` entry slices + `DiskModel` generation.
    /// Changes on any append, truncation/restore (`own_mat`/`sent_mat`), or checkpoint reload (`disk_ptr`).
    pub(crate) fn thread_page_stamp(&self, thread: &str) -> ThreadPageStamp {
        let disk_ptr = self.disk.as_ref().map_or(0, |d| std::sync::Arc::as_ptr(d) as usize);
        let own_disk = if self.own_mat.contains(thread) { None } else { self.disk.as_ref().and_then(|d| d.own.get(thread).copied()) };
        let sent_disk = if self.sent_mat.contains(thread) { None } else { self.disk.as_ref().and_then(|d| d.sent.get(thread).copied()) };
        let own_tail = self.own.get(thread).map(Vec::as_slice).unwrap_or(&[]);
        let sent_tail = self.sent.get(thread).map(Vec::as_slice).unwrap_or(&[]);
        let (own_last_seq, own_last_ord) = own_tail.last().map_or((0, 0), |e| (e.seq, e.ord));
        let (sent_last_seq, sent_last_ord) = sent_tail.last().map_or((0, 0), |e| (e.seq, e.ord));
        ThreadPageStamp {
            disk_ptr,
            own_disk_off: own_disk.map_or(0, |s| s.off),
            own_disk_len: own_disk.map_or(0, |s| s.len),
            own_tail_len: own_tail.len(),
            own_last_seq,
            own_last_ord,
            sent_disk_off: sent_disk.map_or(0, |s| s.off),
            sent_disk_len: sent_disk.map_or(0, |s| s.len),
            sent_tail_len: sent_tail.len(),
            sent_last_seq,
            sent_last_ord,
        }
    }

    /// Newest-first 1-based log line seqs of recent `MessagePosted(role="user")` entries on `thread` (up to 32).
    /// Empty if the thread has no user messages yet or was loaded from a pre-`recent_user_seqs` checkpoint.
    pub fn recent_user_seqs(&self, thread: &str) -> Vec<u32> {
        self.threads
            .get(thread)
            .map(|t| t.recent_user_seqs.iter().rev().copied().collect())
            .unwrap_or_default()
    }
    /// Newest-first 1-based log line seqs of recent non-blank `MessagePosted(role="assistant")` entries on `thread` (up to 32).
    /// Empty if the thread has no non-blank assistant messages yet or was loaded from a pre-`recent_assistant_seqs` checkpoint.
    pub fn recent_assistant_seqs(&self, thread: &str) -> Vec<u32> {
        self.threads
            .get(thread)
            .map(|t| t.recent_assistant_seqs.iter().rev().copied().collect())
            .unwrap_or_default()
    }
    /// Pure in-memory snapshot of a thread's `own` and `sent` index slices + `Arc<DiskModel>`,
    /// taken under a brief `model.read()` guard so all `model.bin` `pread`s run outside the lock.
    pub(crate) fn thread_ents_snap(&self, thread: &str, before: u64) -> ThreadEntsSnap {
        self.ents_snapshot(thread, before, usize::MAX)
    }

    /// Bounded snapshot for callers that only run `resolve().page_picks(before, limit)`.
    /// `page_picks` caps `limit` at 32 plus `LOOKAHEAD`, so keeping `2 * (limit.min(32) + LOOKAHEAD)`
    /// entries per side guarantees identical `picks`, `ids`, `below`, and `above` without cloning
    /// or reading full thread history.
    pub(crate) fn page_ents_snap(&self, thread: &str, before: u64, limit: usize) -> ThreadEntsSnap {
        let cap = limit.min(32);
        self.ents_snapshot(thread, before, 2 * cap.saturating_add(LOOKAHEAD))
    }

    /// The current conversation context always comes from the live tail,
    /// even when the display page itself precedes a history cursor.
    pub(crate) fn context_snap(&self, thread: &str, limit: usize) -> ThreadEntsSnap {
        self.ents_snapshot(thread, 0, limit)
    }

    /// Preview takes eight rows and the ordinary lookahead. Limit each side
    /// independently so the newest 25 merged entries are always available.
    pub(crate) fn preview_snap(&self, thread: &str) -> ThreadEntsSnap {
        self.ents_snapshot(thread, 0, 8 + LOOKAHEAD)
    }

    /// data/1 pages are limited in raw entries. Retain two pages for bot
    /// context. The lookahead alone is enough to decide whether to page again.
    pub(crate) fn data_snap(&self, thread: &str, before: u64) -> ThreadEntsSnap {
        self.ents_snapshot(thread, before, 2 * (32 + LOOKAHEAD))
    }

    /// The live page only needs a fixed tail, including a second lookahead page for bot turn context.
    pub(crate) fn display_snap(&self, thread: &str, before: u64) -> DisplaySnap {
        let entries = self.ents_snapshot(thread, before, DISPLAY_BLOCK * 2 + 32 + 2 * LOOKAHEAD);
        let folds = self.folds.get(thread).map_or(&[][..], Vec::as_slice);
        let end = if before == 0 { folds.len() } else { folds.partition_point(|&ord| (ord as u64) < before) };
        DisplaySnap {
            entries, older_folds: end, newer_folds: folds.len() - end,
            folds: folds[end.saturating_sub(DISPLAY_BLOCK * 2)..end].to_vec(),
        }
    }

    fn ents_snapshot(&self, thread: &str, before: u64, keep: usize) -> ThreadEntsSnap {
        let bound = if before == 0 { TOP } else { before };
        let dlen = self.disk.as_ref().map_or(0, |d| d.all_len);
        let seq_at = if bound > self.next_ord as u64 {
            SeqAt::Known(TOP)
        } else {
            let idx = bound as usize - 1;
            if idx < dlen {
                SeqAt::Disk(idx)
            } else {
                SeqAt::Known(self.all.get(idx - dlen).map_or(TOP, |&s| s as u64))
            }
        };
        let own_disk = if self.own_mat.contains(thread) { None } else { self.disk.as_ref().and_then(|d| d.own.get(thread).copied()) };
        let sent_disk = if self.sent_mat.contains(thread) { None } else { self.disk.as_ref().and_then(|d| d.sent.get(thread).copied()) };
        let mut omitted = Omitted::default();
        let mut tail = |ram: Option<&Vec<Ent>>| {
            let ram = ram.map_or(&[][..], Vec::as_slice);
            // Each new entry receives a fresh ordinal in sequence order.
            // Deletion leaves holes but never reorders either index.
            let end = if before == 0 || keep == usize::MAX { ram.len() }
                else { ram.partition_point(|e| (e.ord as u64) < before) };
            let start = end.saturating_sub(keep);
            omitted.older += start;
            omitted.newer += ram.len() - end;
            ram[start..end].to_vec()
        };
        let own_tail = tail(self.own.get(thread));
        let sent_tail = tail(self.sent.get(thread));
        ThreadEntsSnap { disk: self.disk.clone(), seq_at, own_disk, own_tail, sent_disk, sent_tail, keep, omitted }
    }

    /// Pure in-memory snapshot of a thread's (or `@sub:<thread>` log's) `own` slice for `tail_ents` outside `model.read()`.
    pub(crate) fn tail_ents_snap(&self, thread: &str, n: usize) -> TailEntsSnap {
        let own_disk = if self.own_mat.contains(thread) { None } else { self.disk.as_ref().and_then(|d| d.own.get(thread).copied()) };
        let own = self.own.get(thread).map_or(&[][..], Vec::as_slice);
        TailEntsSnap {
            disk: self.disk.as_ref().map(std::sync::Arc::clone),
            own_disk,
            own_tail: own[own.len().saturating_sub(n)..].to_vec(),
            n,
        }
    }

    /// Pure in-memory snapshot for `has_recent_message` so `DiskModel` preads run outside `model.read()`.
    /// Returns `None` when `msg` already matched `last_user_msg` in O(1), or `Some(snap)` to resolve outside the lock.
    pub(crate) fn recent_message_ents_snap(&self, thread: &str, msg: &str) -> Option<TailEntsSnap> {
        if msg.is_empty() {
            return Some(TailEntsSnap { disk: None, own_disk: None, own_tail: Vec::new(), n: 0 });
        }
        if self.threads.get(thread).is_some_and(|t| t.last_user_msg == msg) {
            return None;
        }
        Some(self.tail_ents_snap(thread, 128))
    }
    /// Pure in-memory snapshot of a thread's `own` slice for `own_ents` outside `model.read()`.
    pub(crate) fn own_ents_snap(&self, thread: &str) -> OwnEntsSnap {
        let own_disk = if self.own_mat.contains(thread) { None } else { self.disk.as_ref().and_then(|d| d.own.get(thread).copied()) };
        OwnEntsSnap {
            disk: self.disk.as_ref().map(std::sync::Arc::clone),
            own_disk,
            own_ram: self.own.get(thread).cloned().unwrap_or_default(),
        }
    }

    /// Pure in-memory selection for `page`: O(log N) binary search.
    /// Pair with `Model::hydrate_page(store, picks)` outside the `Model` lock.
    #[allow(dead_code)] // used by screen-audit via page
    pub fn page_picks(&self, thread: &str, before: u64, limit: usize) -> PagePicks {
        let bound = if before == 0 { TOP } else { before };
        let seq_at = if bound > self.next_ord as u64 { TOP } else { self.all_at(bound as usize - 1).map_or(TOP, |s| s as u64) }; // first entry with ord >= bound
        let (own, sent) = (self.read_own(thread), self.read_sent(thread));
        page_picks_from_slices(&own, &sent, before, seq_at, limit)
    }

    /// Hydrate `PagePicks` from `Store` / `RowCache` without holding the `Model` lock.
    pub fn hydrate_page(store: &Store, p: PagePicks) -> Result<Page> {
        let rows = hydrate_rows(store, &p.picks, true)?;
        Ok(Page { display: p.display, ids: p.ids, below: p.below, above: p.above, rows })
    }

    /// ts.page / Ts.page: the thread's rows older than ordinal `before` (0: newest), `limit` capped at 32
    /// plus the 17-row lookahead, with the counts below and above.
    #[allow(dead_code)] // used by screen-audit
    pub fn page(&self, store: &Store, thread: &str, before: u64, limit: usize) -> Result<Page> {
        Self::hydrate_page(store, self.page_picks(thread, before, limit))
    }
    /// How many entries a thread (or a log such as `@sub:<thread>`) holds.
    pub fn count(&self, thread: &str) -> usize {
        let d = if self.own_mat.contains(thread) { 0 } else { self.disk.as_ref().and_then(|d| d.own.get(thread)).map_or(0, |s| s.len as usize) };
        d + self.own.get(thread).map_or(0, Vec::len)
    }
    /// What a thread's newest page is made of, in brief: its own entries and those it sent elsewhere (how many, the newest's log line). The log only grows,
    /// so a page read at one tip is the same page at that tip (data/mod.rs keeps its previews by it).
    pub fn tip(&self, thread: &str) -> (usize, u32, usize, u32) {
        let side = |mat: &HashSet<String>, disk_map: Option<&HashMap<Box<str>, DiskSlice>>, tail: &HashMap<String, Vec<Ent>>| -> (usize, u32) {
            let (dl, ds) = if mat.contains(thread) { (0, 0) } else { disk_map.and_then(|m| m.get(thread)).map_or((0, 0), |s| (s.len as usize, s.last_seq)) };
            let (tl, ts) = tail.get(thread).map_or((0, 0), |v| (v.len(), v.last().map_or(0, |e| e.seq)));
            (dl + tl, if tl > 0 { ts } else { ds })
        };
        let (a, b) = side(&self.own_mat, self.disk.as_ref().map(|d| &d.own), &self.own);
        let (c, d) = side(&self.sent_mat, self.disk.as_ref().map(|d| &d.sent), &self.sent);
        (a, b, c, d)
    }
    /// Pure in-memory selection for `tail`: newest `n` entries, newest first.
    /// Pair with `Model::hydrate_tail(store, &ents)` outside the `Model` lock.
    #[cfg(test)]
    pub fn tail_ents(&self, thread: &str, n: usize) -> Vec<Ent> {
        let own = self.read_own(thread);
        own.iter().rev().take(n).copied().collect()
    }
    /// Hydrate `tail_ents` from `Store` / `RowCache` without holding the `Model` lock.
    pub fn hydrate_tail(store: &Store, ents: &[Ent]) -> Vec<Row> {
        hydrate_rows(store, ents, false).unwrap_or_default()
    }
    /// A thread's (or a log's) newest `n` entries, newest first, their text whole.
    #[cfg(test)]
    pub fn tail(&self, store: &Store, thread: &str, n: usize) -> Vec<Row> {
        Self::hydrate_tail(store, &self.tail_ents(thread, n))
    }
    /// Snapshot the thread's `own` and `sent` tails (newest-first merged up to `max_ents`) for lock-free context hydration.
    #[cfg(test)]
    pub fn latest_context_ents(&self, thread: &str, max_ents: usize) -> Vec<Ent> {
        let (own, sent) = (self.read_own(thread), self.read_sent(thread));
        let (mut i, mut j) = (own.len(), sent.len());
        let mut out = Vec::with_capacity(max_ents.min(own.len() + sent.len()));
        while out.len() < max_ents && (i > 0 || j > 0) {
            let take_own = match (i > 0, j > 0) {
                (true, true) => own[i - 1].seq >= sent[j - 1].seq,
                (true, false) => true,
                (false, true) => false,
                (false, false) => break,
            };
            if take_own { i -= 1; out.push(own[i]); } else { j -= 1; out.push(sent[j]); }
        }
        out
    }
    /// Hydrate `latest_context` from newest-first `ents` in progressive batches (`16, 32, 64, 128, 256, 512...`)
    /// so short tails stay tiny while deep tool-heavy threads finish in O(log N) `store.get_many` calls.
    pub fn hydrate_latest_context(store: &Store, ents: &[Ent]) -> Result<Vec<Row>> {
        let (mut human, mut agent, mut out) = (false, false, Vec::new());
        let mut off = 0usize;
        let mut chunk_sz = 16usize;
        while off < ents.len() && !(human && agent) {
            let end = (off + chunk_sz).min(ents.len());
            let rows = hydrate_rows(store, &ents[off..end], true)?;
            for r in rows {
                if human && agent { return Ok(out) }
                if r.kind == "msg" && r.role == "user" { human = true }
                else if r.kind == "msg" && r.role == "assistant" && !r.text.trim().is_empty() { agent = true }
                out.push(r);
            }
            off = end;
            chunk_sz = (chunk_sz * 2).min(1024);
        }
        Ok(out)
    }
    /// The thread's newest entries, newest first, up to the latest human prompt and the latest assistant text.
    /// O(k) two-pointer reverse merge over `own` and `sent` instead of cloning and sorting all entries.
    #[cfg(test)]
    pub fn latest_context(&self, store: &Store, thread: &str) -> Result<Vec<Row>> {
        let (own, sent) = (self.read_own(thread), self.read_sent(thread));
        let (mut i, mut j) = (own.len(), sent.len());
        let (mut human, mut agent, mut out) = (false, false, Vec::new());
        let mut batch_sz = 16usize;
        let mut batch: Vec<Ent> = Vec::with_capacity(batch_sz);
        while !(human && agent) && (i > 0 || j > 0) {
            batch.clear();
            while batch.len() < batch_sz && (i > 0 || j > 0) {
                let take_own = match (i > 0, j > 0) {
                    (true, true) => own[i - 1].seq >= sent[j - 1].seq,
                    (true, false) => true,
                    (false, true) => false,
                    (false, false) => break,
                };
                if take_own { i -= 1; batch.push(own[i]); } else { j -= 1; batch.push(sent[j]); }
            }
            for r in hydrate_rows(store, &batch, true)? {
                if human && agent { return Ok(out) }
                if r.kind == "msg" && r.role == "user" { human = true }
                else if r.kind == "msg" && r.role == "assistant" && !r.text.trim().is_empty() { agent = true }
                out.push(r);
            }
            batch_sz = (batch_sz * 2).min(1024);
        }
        Ok(out)
    }
    #[cfg(test)]
    pub fn entries(&self) -> u32 { self.next_ord }
    /// The log line (1-based) of a setting's latest value, if it has one.
    pub fn setting_seq(&self, key: &str) -> Option<u32> {
        if let Some(v) = self.settings.get(key) { return *v }
        self.disk.as_ref().and_then(|d| d.setting_seq(key))
    }
    /// Non-blocking in-memory check for `setting_seq`: returns `Ok(seq)` if resolved in RAM,
    /// or `Err(disk)` so the caller can drop `model.read()` before doing disk `pread`.
    pub(crate) fn setting_seq_or_disk(&self, key: &str) -> Result<Option<u32>, std::sync::Arc<DiskModel>> {
        if let Some(v) = self.settings.get(key) { return Ok(*v) }
        match &self.disk {
            Some(d) => Err(std::sync::Arc::clone(d)),
            None => Ok(None),
        }
    }
    /// Pure in-memory snapshot for resolving setting prefixes and exact keys outside `model.read()`.
    /// Clones only the `Arc<DiskModel>` handle and matching RAM deltas (zero disk `pread` under the lock).
    pub(crate) fn settings_snapshot(&self, prefixes: &[&str], exact: &[&str]) -> SettingsSnapshot {
        let mut ram_deltas: Vec<(String, Option<u32>)> = Vec::new();
        for &prefix in prefixes {
            for (k, v) in self.settings.range(prefix.to_string()..).take_while(|(k, _)| k.starts_with(prefix)) {
                ram_deltas.push((k.clone(), *v));
            }
        }
        let mut exact_ram: Vec<(String, Option<Option<u32>>)> = Vec::with_capacity(exact.len());
        for &k in exact {
            exact_ram.push((k.to_string(), self.settings.get(k).copied()));
        }
        SettingsSnapshot {
            disk: self.disk.as_ref().map(std::sync::Arc::clone),
            prefixes: prefixes.iter().map(|s| (*s).to_string()).collect(),
            ram_deltas,
            exact_ram,
        }
    }
    /// Keys starting with `prefix`, in order, with the log line of their latest value.
    pub fn settings_with_prefix(&self, prefix: &str) -> impl Iterator<Item = (String, u32)> {
        let mut out = BTreeMap::new();
        if let Some(d) = &self.disk { d.settings_with_prefix(prefix, &mut out); }
        for (k, v) in self.settings.range(prefix.to_string()..).take_while(|(k, _)| k.starts_with(prefix)) {
            match v { Some(s) => { out.insert(k.clone(), *s); } None => { out.remove(k); } }
        }
        out.into_iter()
    }
    #[cfg(test)]
    pub fn settings_count(&self) -> usize {
        let Some(d) = &self.disk else { return self.settings.values().filter(|v| v.is_some()).count() };
        let mut n = d.settings_count as isize;
        for (k, v) in &self.settings {
            let had = d.setting_seq(k).is_some();
            match (had, v.is_some()) {
                (false, true) => n += 1,
                (true, false) => n -= 1,
                _ => {}
            }
        }
        n.max(0) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    fn fixtures() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test/hub/fixtures") }
    #[test] fn tail_snapshot_copies_only_requested_entries() {
        let mut model = Model::default();
        model.own.insert("t".into(), (1..=10_000).map(|i| Ent { seq: i, ord: i }).collect());
        for n in [0, 1, 128, usize::MAX] {
            let snap = model.tail_ents_snap("t", n);
            assert_eq!(snap.own_tail.len(), n.min(10_000));
            assert_eq!(snap.resolve(), model.tail_ents("t", n));
        }
    }
    #[test] fn older_cursor_past_one_disk_index() {
        let p = crate::plat::tmp::file("model-cursor", "events.jsonl");
        let mut log = String::new();
        for i in 1..=256 {
            // a's sent index ends at 128, its own index continues through 256.
            let (thread, prefix) = if i <= 128 { ("b", "t:a:") } else { ("a", "") };
            log.push_str(&format!(r#"{{"$":"MessagePosted","thread":"{thread}","msg":"{prefix}m{i}","at":{i}}}"#));
            log.push('\n');
        }
        std::fs::write(&p, log).unwrap();
        let store = Store::open(&p).unwrap();
        let full = Model::build(&store).unwrap();
        assert!(full.save(&store).unwrap());
        let loaded = Model::load(&store).unwrap();
        let disk = loaded.disk.as_ref().unwrap();
        let sent = disk.sent["a"];
        assert_eq!(sent.last_seq, 128);
        assert_eq!(disk.before_in_slice(DiskSlice { off: 0, len: 0, last_seq: 0 }, 1), Some(0));
        for (seq, end) in [(1, 0), (128, 127), (129, 128), (u64::MAX, 128)] {
            assert_eq!(disk.before_in_slice(sent, seq), Some(end));
        }
        for before in [128, 129, 144, 256] {
            let a = full.thread_ents_snap("a", before).resolve().page_picks(before, 32);
            let b = loaded.data_snap("a", before).resolve().page_picks(before, 32);
            assert_eq!((&a.picks, &a.ids, a.above, a.below), (&b.picks, &b.ids, b.above, b.below));
        }
    }

    #[test] fn older_cursor_is_bounded_and_matches_full_index() {
        let mut model = Model::default();
        for i in 1..=100_000 {
            model.next_ord = i;
            model.all.push(i);
            let index = if i % 3 == 0 { &mut model.sent } else { &mut model.own };
            index.entry("t".into()).or_default().push(Ent { seq: i, ord: i });
        }
        let latest = model.context_snap("t", 128).resolve();
        assert_eq!(latest.own.len(), 128);
        assert_eq!(latest.sent.len(), 128);
        assert_eq!(latest.latest_context_ents(128), model.thread_ents_snap("t", 0).resolve().latest_context_ents(128));
        // Reference implementation from the full-index path. Keep its
        // sort/truncate independent from the reverse merge under test.
        let reference = |before| {
            let full = model.thread_ents_snap("t", before).resolve();
            let lim = 32 + LOOKAHEAD;
            let a = before_seq(&full.own, full.seq_at);
            let b = before_seq(&full.sent, full.seq_at);
            let mut picks: Vec<_> = full.own[a.saturating_sub(lim)..a].iter()
                .chain(&full.sent[b.saturating_sub(lim)..b]).copied().collect();
            picks.sort_by(|x, y| y.seq.cmp(&x.seq));
            picks.truncate(lim);
            let below = if picks.len() == lim {
                let last = picks.last().unwrap().seq as u64;
                (before_seq(&full.own, last) + before_seq(&full.sent, last)) as u64
            } else { 0 };
            let above = (full.own.len() + full.sent.len() - a - b) as u64;
            let mut ids: Vec<_> = picks.iter().map(|e| e.ord as u64).collect();
            ids.sort_unstable_by(|x, y| y.cmp(x));
            ids.dedup();
            ids.retain(|n| *n < before);
            ids.truncate(32);
            PagePicks { display: None, picks, below, above, ids }
        };
        for before in [1, 2, 49, 128, 384, 50_000, 99_999, 100_001] {
            let bounded = model.data_snap("t", before).resolve();
            assert!(bounded.own.len() + bounded.sent.len() <= 4 * (32 + LOOKAHEAD));
            let a = reference(before);
            let b = bounded.page_picks(before, 32);
            assert_eq!((&a.picks, &a.ids, a.above, a.below), (&b.picks, &b.ids, b.above, b.below));
            let (_, display) = model.display_snap("t", before).pick(32);
            assert_eq!(display.picks, a.picks);
            assert_eq!((display.above, display.below), (a.above, a.below));
        }
    }

    // a model saved and loaded is the model, and the lines past the save are folded onto it
    #[test] fn a_model_saved_by_another_fold_is_folded_again() {
        let d = crate::plat::tmp::dir("model-st");
        let p = d.join("events.jsonl"); std::fs::copy(fixtures().join("pages.jsonl"), &p).unwrap();
        let s = Store::open(&p).unwrap(); let m = Model::open(&s).unwrap(); assert!(m.save(&s).unwrap()); assert!(Model::load(&s).is_some(), "its own fold: it loads");
        let f = Model::path(&s); let raw = std::fs::read(&f).unwrap(); let nl = raw.iter().position(|b| *b == b'\n').unwrap();
        let mut h: Value = serde_json::from_slice(&raw[..nl]).unwrap();
        let rewrite = |h: &Value| { let mut b = serde_json::to_vec(h).unwrap(); b.extend_from_slice(&raw[nl..]); std::fs::write(&f, b).unwrap(); };
        h["stamp"] = json!(2); rewrite(&h); assert!(Model::load(&s).is_none(), "another fold's");
        h.as_object_mut().unwrap().shift_remove("stamp"); rewrite(&h); assert!(Model::load(&s).is_none(), "from before stamps");
        assert_eq!(Model::open(&s).unwrap().digest(), m.digest(), "the log gives the same model");
    }
    #[test] fn a_saved_model_loads_and_takes_the_tail() {
        let d = crate::plat::tmp::dir("model-ck");
        let p = d.join("events.jsonl"); let all = std::fs::read_to_string(fixtures().join("pages.jsonl")).unwrap();
        let lines: Vec<&str> = all.lines().collect(); let cut = lines.len() / 2;
        std::fs::write(&p, lines[..cut].iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let s = Store::open(&p).unwrap(); let m = Model::open(&s).unwrap(); assert!(m.save(&s).unwrap());
        { use std::io::Write; let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap(); for l in &lines[cut..] { writeln!(f, "{l}").unwrap(); } }
        let s2 = Store::open(&p).unwrap(); let loaded = Model::open(&s2).unwrap(); assert_eq!(loaded.lines as usize, s2.len(), "the tail was folded");
        let fresh = Model::build(&s2).unwrap();
        assert_eq!(loaded.digest(), fresh.digest(), "checkpoint plus tail is the whole fold");
        std::fs::write(&p, "{\"$\":\"ProjectCreated\",\"id\":\"q\",\"title\":\"q\",\"root\":\"/q\",\"at\":1}\n").unwrap();
        let other = Model::open(&Store::open(&p).unwrap()).unwrap(); assert_eq!(other.projects.len(), 1, "a checkpoint of another log is not used");
    }
    #[test] fn a_torn_tail_does_not_move_the_ordinals() {
        let t = crate::plat::tmp::file("model-torn", "events.jsonl");
        let mut b = std::fs::read(fixtures().join("pages.jsonl")).unwrap(); b.extend(b"{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"ms"); std::fs::write(&t, b).unwrap();
        let s = Store::open(&t).unwrap(); let m = Model::build(&s).unwrap(); assert_eq!(m.entries(), 895);
    }
    #[test] fn disk_backed_model_serves_settings_prefix_removal_and_pages() {
        let d = crate::plat::tmp::dir("model-disk-v2");
        let p = d.join("events.jsonl");
        let mut lines = Vec::new();
        lines.push(r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"T","at":1}"#.to_string());
        for i in 0..200 {
            lines.push(format!(r#"{{"$":"SettingSet","key":"k.{i:04}","value":"v{i}","at":{}}}"#, i + 2));
        }
        lines.push(r#"{"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"hello","at":300}"#.to_string());
        lines.push(r#"{"$":"MessagePosted","thread":"t1","msg":"m2","role":"assistant","text":"world","at":301}"#.to_string());
        std::fs::write(&p, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let s = Store::open(&p).unwrap();
        let m = Model::build(&s).unwrap();
        assert!(m.save(&s).unwrap());
        let mut loaded = Model::load(&s).expect("loads fmt-2 disk-backed model");
        assert!(loaded.disk.is_some());
        assert_eq!(loaded.settings_count(), 200);
        assert_eq!(loaded.setting_seq("k.0000"), Some(2));
        assert_eq!(loaded.setting_seq("k.0199"), Some(201));
        assert_eq!(loaded.settings_with_prefix("k.01").count(), 100);
        assert_eq!(loaded.count("t1"), 2);
        for before in [1, 2, 3] {
            let full = loaded.thread_ents_snap("t1", before).resolve().page_picks(before, 32);
            let bounded = loaded.data_snap("t1", before).resolve().page_picks(before, 32);
            assert_eq!((full.picks, full.above, full.below), (bounded.picks, bounded.above, bounded.below));
        }
        let pg = loaded.page(&s, "t1", 0, 10).unwrap();
        assert_eq!(pg.rows.len(), 2);
        // Apply live delta: remove one key, add one key, append one message
        s.append(r#"{"$":"SettingSet","key":"k.0050","value":"","at":400}"#).unwrap();
        s.append(r#"{"$":"SettingSet","key":"k.9999","value":"live","at":401}"#).unwrap();
        loaded.apply_line((s.len() - 1) as u32, &s.get(s.len() - 2).unwrap());
        loaded.apply_line(s.len() as u32, &s.get(s.len() - 1).unwrap());
        assert_eq!(loaded.setting_seq("k.0050"), None);
        assert_eq!(loaded.setting_seq("k.9999"), Some(s.len() as u32));
        assert_eq!(loaded.settings_count(), 200);
        assert_eq!(loaded.digest(), Model::build(&s).unwrap().digest());

        assert_eq!(loaded.tail_ents_snap("t1", 1).resolve(), loaded.tail_ents("t1", 1));
        loaded.own.entry("t1".into()).or_default().push(Ent { seq: 206, ord: 3 });
        for n in [1, 2, usize::MAX] {
            assert_eq!(loaded.tail_ents_snap("t1", n).resolve(), loaded.tail_ents("t1", n));
        }
        let full = loaded.read_own("t1");
        loaded.own.insert("t1".into(), full);
        loaded.own_mat.insert("t1".into());
        let snap = loaded.tail_ents_snap("t1", 4);
        assert!(snap.own_disk.is_none());
        assert_eq!(snap.resolve(), loaded.tail_ents("t1", 4));
    }
    #[test] fn page_ents_snap_matches_thread_ents_snap_across_disk_ram_deletions_and_limits() {
        let d = crate::plat::tmp::dir("model-page-ents-snap");
        let p = d.join("events.jsonl");
        let mut lines = Vec::new();
        lines.push(r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":1}"#.to_string());
        lines.push(r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"T2","at":2}"#.to_string());
        // 160 disk entries mixing own messages, sent (reply) messages, and deletions.
        for i in 0..160u32 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            lines.push(format!(
                r#"{{"$":"MessagePosted","thread":"t1","msg":"m{i}","role":"{role}","text":"msg {i}","at":{}}}"#,
                100 + i
            ));
            if i % 7 == 0 {
                lines.push(format!(
                    r#"{{"$":"MessagePosted","thread":"t2","msg":"s{i}","role":"assistant","text":"sent {i}","to":"t1","at":{}}}"#,
                    100 + i
                ));
            }
            if i % 19 == 3 {
                lines.push(format!(r#"{{"$":"MessageDeleted","thread":"t1","msg":"m{i}","at":{}}}"#, 2000 + i));
            }
        }
        std::fs::write(&p, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let s = Store::open(&p).unwrap();
        let m = Model::build(&s).unwrap();
        assert!(m.save(&s).unwrap());
        let mut loaded = Model::load(&s).expect("loads disk-backed model");
        assert!(loaded.disk.is_some());
        // Append 80 live RAM entries (including deletions and sent entries) after checkpoint.
        for i in 160..240u32 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let line = format!(
                r#"{{"$":"MessagePosted","thread":"t1","msg":"m{i}","role":"{role}","text":"msg {i}","at":{}}}"#,
                100 + i
            );
            s.append(&line).unwrap();
            loaded.apply_line(s.len() as u32, &line);
            if i % 9 == 0 {
                let sline = format!(
                    r#"{{"$":"MessagePosted","thread":"t2","msg":"s{i}","role":"assistant","text":"sent {i}","to":"t1","at":{}}}"#,
                    100 + i
                );
                s.append(&sline).unwrap();
                loaded.apply_line(s.len() as u32, &sline);
            }
            if i % 17 == 5 {
                let dline = format!(r#"{{"$":"MessageDeleted","thread":"t1","msg":"m{i}","at":{}}}"#, 3000 + i);
                s.append(&dline).unwrap();
                loaded.apply_line(s.len() as u32, &dline);
            }
        }
        let max_ord = loaded.next_ord as u64;
        for before in [0, 1, 25, 80, 155, 185, 220, max_ord, max_ord + 10] {
            for limit in [1, 16, 32, 48, 64, usize::MAX] {
                let full = loaded.thread_ents_snap("t1", before).resolve().page_picks(before, limit);
                let bounded = loaded.page_ents_snap("t1", before, limit).resolve().page_picks(before, limit);
                assert_eq!(
                    (bounded.picks, bounded.ids, bounded.below, bounded.above),
                    (full.picks, full.ids, full.below, full.above),
                    "mismatch for before={before} limit={limit}"
                );
            }
        }
    }
    #[test]
    #[ignore = "perf microbenchmark; run with --ignored --nocapture"]
    fn bench_page_ents_snap_live_scale() {
        let d = crate::plat::tmp::dir("model-bench-page-snap");
        let p = d.join("events.jsonl");
        let mut buf = String::with_capacity(2 * 1024 * 1024);
        buf.push_str(r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"Long","at":1}"#);
        buf.push('\n');
        for i in 0..15_000u32 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            buf.push_str(&format!(
                "{{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"m{i}\",\"role\":\"{role}\",\"text\":\"x\",\"at\":{}}}\n",
                100 + i
            ));
        }
        std::fs::write(&p, &buf).unwrap();
        let s = Store::open(&p).unwrap();
        let m = Model::build(&s).unwrap();
        assert!(m.save(&s).unwrap());
        let mut loaded = Model::load(&s).expect("loads disk-backed model");
        for i in 15_000..20_000u32 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let line = format!(
                "{{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"m{i}\",\"role\":\"{role}\",\"text\":\"x\",\"at\":{}}}",
                100 + i
            );
            s.append(&line).unwrap();
            loaded.apply_line(s.len() as u32, &line);
        }
        let iters = 100u32;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let snap = loaded.thread_ents_snap("t1", 0);
            std::hint::black_box(snap.resolve().page_picks(0, 32));
        }
        let old_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let snap = loaded.page_ents_snap("t1", 0, 32);
            std::hint::black_box(snap.resolve().page_picks(0, 32));
        }
        let new_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        // Also measure the lock-hold portion alone (snapshot without resolve).
        let t2 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(loaded.thread_ents_snap("t1", 0));
        }
        let old_snap_us = t2.elapsed().as_secs_f64() * 1_000_000.0 / iters as f64;
        let t3 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(loaded.page_ents_snap("t1", 0, 32));
        }
        let new_snap_us = t3.elapsed().as_secs_f64() * 1_000_000.0 / iters as f64;
        eprintln!(
            "BENCH_PAGE_ENTS_SNAP_20K (15k disk + 5k RAM):\n  snap+resolve+picks: old={old_ms:.3}ms | new={new_ms:.3}ms ({:.1}x faster)\n  lock-hold snap only: old={old_snap_us:.1}us | new={new_snap_us:.1}us ({:.1}x faster)",
            old_ms / new_ms.max(0.0001),
            old_snap_us / new_snap_us.max(0.01)
        );
    }
    #[test] fn has_recent_message_deduplicates_persisted_ids_across_restart() {
        let d = crate::plat::tmp::dir("model-dedup");
        let p = d.join("events.jsonl");
        std::fs::write(&p, concat!(
            "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p1\",\"root\":\"/p1\",\"at\":1}\n",
            "{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"t1\",\"at\":2}\n",
            "{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"u100-1\",\"role\":\"user\",\"text\":\"first\",\"at\":3}\n",
            "{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"a100-1\",\"role\":\"assistant\",\"text\":\"reply\",\"at\":4}\n",
            "{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"u100-2\",\"role\":\"user\",\"text\":\"second\",\"at\":5}\n"
        )).unwrap();
        // Simulate reopening the hub after a restart from both the persisted log and disk-backed checkpoint
        let s = Store::open(&p).unwrap();
        let m = Model::open(&s).unwrap();
        assert!(m.save(&s).unwrap());
        let disk_m = Model::load(&s).expect("loads fmt-2 disk-backed model");
        for model in [&m, &disk_m] {
            assert!(model.has_recent_message(&s, "t1", "u100-2"), "latest user msg matched in O(1)");
            assert!(model.has_recent_message(&s, "t1", "u100-1"), "earlier recent msg matched from tail");
            assert!(!model.has_recent_message(&s, "t1", "u100-999"), "unseen msg is not a duplicate");
            assert!(!model.has_recent_message(&s, "t2", "u100-1"), "other thread does not collide");
        }
    }

    #[test]
    fn advance_checkpoint_off_lock_parity_and_concurrent_appends() {
        let d = crate::plat::tmp::dir("model-advance-ckpt");
        let p = d.join("events.jsonl");
        let init_lines = vec![
            json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/p1","at":1}).to_string(),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":2}).to_string(),
            json!({"$":"SettingSet","key":"k.keep","value":"v1","at":3}).to_string(),
            json!({"$":"SettingSet","key":"k.overwrite","value":"old","at":4}).to_string(),
            json!({"$":"SettingSet","key":"k.drop","value":"bye","at":5}).to_string(),
            json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"first","at":6}).to_string(),
            json!({"$":"MessagePosted","thread":"t1","msg":"m2","role":"assistant","text":"reply","at":7}).to_string(),
            json!({"$":"ActivityLogged","thread":"t1","act":"a1","tone":"tool","kind":"tool","summary":"s1","at":8}).to_string(),
        ];
        std::fs::write(&p, init_lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let s = Store::open(&p).unwrap();

        // No checkpoint on disk yet -> returns Ok(false) so caller falls back to cold seed.
        assert!(!Model::advance_checkpoint(&s, s.len()).unwrap());

        // Seed initial checkpoint at initial length.
        let m0 = Model::build(&s).unwrap();
        assert!(m0.save(&s).unwrap());
        // Already at target -> returns Ok(false).
        assert!(!Model::advance_checkpoint(&s, s.len()).unwrap());

        // Append tail batch 1 (covered by `target`): overwrites, removals, messages, activities, and MessageDeleted.
        let tail1 = vec![
            json!({"$":"SettingSet","key":"k.overwrite","value":"new","at":9}).to_string(),
            json!({"$":"SettingSet","key":"k.drop","value":"","at":10}).to_string(),
            json!({"$":"SettingSet","key":"k.added","value":"v2","at":11}).to_string(),
            json!({"$":"MessagePosted","thread":"t1","msg":"m3","role":"user","text":"third","at":12}).to_string(),
            json!({"$":"MessageDeleted","thread":"t1","msg":"m2","at":13}).to_string(),
            json!({"$":"ActivityLogged","thread":"t1","act":"a2","tone":"tool","kind":"tool","summary":"s2","at":14}).to_string(),
        ];
        for l in &tail1 { s.append(l).unwrap(); }
        let target = s.len();

        // Append tail batch 2 PAST `target` to simulate concurrent writes while `advance_checkpoint` runs!
        let tail2 = vec![
            json!({"$":"MessagePosted","thread":"t1","msg":"m4","role":"assistant","text":"after target","at":15}).to_string(),
            json!({"$":"SettingSet","key":"k.after","value":"post","at":16}).to_string(),
        ];
        for l in &tail2 { s.append(l).unwrap(); }
        assert!(s.len() > target);

        // Advance checkpoint strictly to `target` (even though `s.len() > target`).
        assert!(Model::advance_checkpoint(&s, target).unwrap());

        // Reloaded checkpoint must be at `target`, and `Model::open(&s)` must match `Model::build(&s)` 100%!
        let loaded_ckpt = Model::load(&s).expect("advanced checkpoint must load cleanly");
        assert_eq!(loaded_ckpt.lines as usize, target);
        assert_eq!(loaded_ckpt.setting_seq("k.drop"), None);
        assert!(loaded_ckpt.setting_seq("k.added").is_some());

        let opened = Model::open(&s).unwrap();
        let fresh = Model::build(&s).unwrap();
        assert_eq!(opened.digest(), fresh.digest(), "advanced checkpoint + tail must match fresh Model::build");

        let _ = init_lines.len();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn active_turns_parity_across_live_apply_deletes_and_checkpoint_load() {
        let d = crate::plat::tmp::dir("model-active-turns");
        let p = d.join("events.jsonl");
        let mut lines = vec![
            json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/p1","at":1}).to_string(),
        ];
        // Create 15,000 threads, 5 active (3 running, 2 failed), 2 deleted while active.
        for i in 0..15_000usize {
            lines.push(json!({"$":"ThreadCreated","id":format!("t-{i:05}"),"project":"p1","title":format!("Thread {i}"),"at":2}).to_string());
        }
        lines.push(json!({"$":"TurnChanged","thread":"t-00010","state":"running","at":3}).to_string());
        lines.push(json!({"$":"TurnChanged","thread":"t-00100","state":"failed","at":3}).to_string());
        lines.push(json!({"$":"TurnChanged","thread":"t-01000","state":"running","at":3}).to_string());
        lines.push(json!({"$":"TurnChanged","thread":"t-05000","state":"failed","at":3}).to_string());
        lines.push(json!({"$":"TurnChanged","thread":"t-10000","state":"running","at":3}).to_string());
        lines.push(json!({"$":"TurnChanged","thread":"t-00020","state":"running","at":3}).to_string());
        lines.push(json!({"$":"TurnChanged","thread":"t-00020","state":"completed","at":4}).to_string());
        lines.push(json!({"$":"TurnChanged","thread":"t-00030","state":"running","at":3}).to_string());
        lines.push(json!({"$":"ThreadDeleted","id":"t-00030","at":4}).to_string());
        lines.push(json!({"$":"TurnChanged","thread":"t-00030","state":"failed","at":5}).to_string());
        std::fs::write(&p, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let s = Store::open(&p).unwrap();

        let live = Model::build(&s).unwrap();
        let expected: HashSet<String> = live.threads.iter()
            .filter(|(_, th)| !th.deleted && (th.turn == "running" || th.turn == "failed"))
            .map(|(k, _)| k.clone())
            .collect();
        assert_eq!(expected.len(), 5);
        assert_eq!(live.active_turns, expected, "live Model::active_turns must match full threads scan");

        // Save checkpoint and reload from disk: active_turns must still match 100%.
        assert!(live.save(&s).unwrap());
        let loaded = Model::load(&s).expect("checkpoint must load");
        assert_eq!(loaded.active_turns, expected, "loaded Model::active_turns must match full threads scan");

        // Microbenchmark: 1,000 iterations of active_turns scan vs full 15,000-thread scan.
        let t0 = std::time::Instant::now();
        let mut c_full = 0usize;
        for _ in 0..1000 {
            for (_, th) in &loaded.threads {
                if !th.deleted && (th.turn == "running" || th.turn == "failed") { c_full += 1; }
            }
        }
        let full_elapsed = t0.elapsed();
        let t1 = std::time::Instant::now();
        let mut c_fast = 0usize;
        for _ in 0..1000 {
            for k in &loaded.active_turns {
                if let Some(th) = loaded.threads.get(k) {
                    if !th.deleted && (th.turn == "running" || th.turn == "failed") { c_fast += 1; }
                }
            }
        }
        let fast_elapsed = t1.elapsed();
        assert_eq!(c_full, c_fast);
        eprintln!(
            "BENCH model active_turns (15,000 threads, 5 active, 1000 iters): full_scan={:?} vs active_turns={:?}",
            full_elapsed, fast_elapsed
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn active_worktrees_parity_across_live_apply_deletes_and_checkpoint_load() {
        let d = crate::plat::tmp::dir("model-active-worktrees");
        let p = d.join("events.jsonl");
        let mut lines = vec![
            json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/p1","at":1}).to_string(),
            json!({"$":"ProjectCreated","id":"p2","title":"P2","root":"/p2","at":1}).to_string(),
        ];
        for i in 0..15_000usize {
            let wt = if i < 20 { format!("/wt/shared-{}", i % 5) } else { String::new() };
            lines.push(json!({"$":"ThreadCreated","id":format!("t-{i:05}"),"project":"p1","title":format!("T {i}"),"worktree":wt,"at":2}).to_string());
        }
        // Duplicate worktree set, change worktree, clear worktree, move project, delete twice, WorktreeSet on deleted.
        lines.push(json!({"$":"WorktreeSet","id":"t-00000","branch":"b0","worktree":"/wt/moved","at":3}).to_string());
        lines.push(json!({"$":"WorktreeSet","id":"t-00001","branch":"b1","worktree":"","at":3}).to_string());
        lines.push(json!({"$":"ThreadProjectSet","id":"t-00002","project":"p2","at":4}).to_string());
        lines.push(json!({"$":"ThreadDeleted","id":"t-00003","at":5}).to_string());
        lines.push(json!({"$":"ThreadDeleted","id":"t-00003","at":6}).to_string()); // idempotent delete
        lines.push(json!({"$":"WorktreeSet","id":"t-00003","branch":"b3","worktree":"/wt/ghost","at":7}).to_string()); // deleted thread must not re-enter
        lines.push(json!({"$":"ThreadProjectSet","id":"t-00003","project":"p2","at":8}).to_string());
        lines.push(json!({"$":"WorktreeSet","id":"t-00500","branch":"b500","worktree":"/wt/new-500","at":9}).to_string());
        // Overwrite an existing live thread id via ThreadCreated
        lines.push(json!({"$":"ThreadCreated","id":"t-00004","project":"p1","title":"Replaced","worktree":"/wt/replaced","at":10}).to_string());
        std::fs::write(&p, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let s = Store::open(&p).unwrap();

        let expected_of = |m: &Model| -> HashMap<String, usize> {
            let mut exp = HashMap::new();
            for th in m.threads.values() {
                if !th.deleted && !th.worktree.is_empty() {
                    *exp.entry(th.worktree.clone()).or_insert(0) += 1;
                }
            }
            exp
        };

        let live = Model::build(&s).unwrap();
        let expected = expected_of(&live);
        assert_eq!(live.active_worktrees, expected, "live Model::active_worktrees must match full threads scan");
        assert!(!live.active_worktrees.contains_key("/wt/ghost"));
        assert_eq!(live.active_worktrees.get("/wt/moved").copied(), Some(1));
        assert_eq!(live.active_worktrees.get("/wt/new-500").copied(), Some(1));
        assert_eq!(live.active_worktrees.get("/wt/replaced").copied(), Some(1));

        // Save checkpoint and reload from disk: active_worktrees must still match 100%.
        assert!(live.save(&s).unwrap());
        let loaded = Model::load(&s).expect("checkpoint must load");
        assert_eq!(loaded.active_worktrees, expected, "loaded Model::active_worktrees must match full threads scan");

        // Microbenchmark: 1,000 iterations of active_worktrees.keys() vs full 15,000-thread scan.
        let t0 = std::time::Instant::now();
        let mut n_full = 0usize;
        for _ in 0..1000 {
            let wts: Vec<String> = loaded.threads.values()
                .filter(|t| !t.deleted && !t.worktree.is_empty())
                .map(|t| t.worktree.clone())
                .collect();
            n_full += wts.len();
        }
        let full_elapsed = t0.elapsed();
        let t1 = std::time::Instant::now();
        let mut n_fast = 0usize;
        for _ in 0..1000 {
            let wts: Vec<String> = loaded.active_worktrees.keys().cloned().collect();
            n_fast += wts.len();
        }
        let fast_elapsed = t1.elapsed();
        assert!(n_full > 0 && n_fast > 0);
        eprintln!(
            "BENCH model active_worktrees (15,000 threads, {} unique wts, 1000 iters): full_scan={:?} vs active_worktrees={:?} ({:.1}x)",
            loaded.active_worktrees.len(),
            full_elapsed,
            fast_elapsed,
            full_elapsed.as_secs_f64() / fast_elapsed.as_secs_f64().max(1e-9),
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn secondary_indexes_parity_across_mutations_and_checkpoint() {
        let d = crate::plat::tmp::dir("model-secondary-indexes");
        let p = d.join("events.jsonl");
        let events = vec![
            json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/p1","at":1}),
            json!({"$":"ProjectCreated","id":"p2","title":"P2","root":"/p2","at":1}),
            // Normal, mailcoord, mail-run, projectless, and zero-activity threads
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":10}),
            json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"T2","at":0}),
            json!({"$":"ThreadCreated","id":"t3","project":"","title":"Projectless","at":20}),
            json!({"$":"ThreadCreated","id":"mailcoord-bot1","project":"p1","title":"Coord","at":30}),
            json!({"$":"ThreadCreated","id":"run-123","project":"p1","title":"Run","at":40}),
            json!({"$":"ThreadCreated","id":"run456","project":"p2","title":"Run2","at":50}),
            // Move projects: p1 -> p2, empty -> p2, p2 -> empty, mailcoord p1 -> empty -> p2
            json!({"$":"ThreadProjectSet","id":"t1","project":"p2","at":51}),
            json!({"$":"ThreadProjectSet","id":"t3","project":"p2","at":52}),
            json!({"$":"ThreadProjectSet","id":"t3","project":"","at":53}),
            json!({"$":"ThreadProjectSet","id":"mailcoord-bot1","project":"","at":54}),
            json!({"$":"ThreadProjectSet","id":"mailcoord-bot1","project":"p2","at":55}),
            // Pending changes: 0 -> 2 -> 0, and non-zero kept
            json!({"$":"PendingChanged","thread":"t1","count":2,"at":56}),
            json!({"$":"PendingChanged","thread":"t2","count":1,"at":57}),
            json!({"$":"PendingChanged","thread":"t1","count":0,"at":58}),
            // TurnChanged & activity updates (including 0 -> >0 and >0 -> >0)
            json!({"$":"TurnChanged","thread":"t2","state":"running","at":60}),
            json!({"$":"TurnChanged","thread":"t1","state":"failed","at":70}),
            json!({"$":"TurnChanged","thread":"t1","state":"completed","at":80}),
            // MessagePosted / ActivityLogged / Reminded updating activity
            json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"hi","at":90}),
            json!({"$":"ActivityLogged","thread":"t2","act":"a1","tone":"tool","kind":"Read","summary":"read","at":100}),
            json!({"$":"Reminded","thread":"t2","id":"r1","text":"ping","at":110}),
            // Overwrite existing thread via ThreadCreated
            json!({"$":"ThreadCreated","id":"t2","project":"p2","title":"T2 replaced","at":120}),
            // Delete thread (including removing last thread from a project bucket p1)
            json!({"$":"ThreadDeleted","id":"run-123","at":130}),
            json!({"$":"ThreadDeleted","id":"run-123","at":131}), // idempotent
            // Mutations after delete must not re-index
            json!({"$":"TurnChanged","thread":"run-123","state":"running","at":132}),
            json!({"$":"PendingChanged","thread":"run-123","count":3,"at":133}),
            json!({"$":"ThreadProjectSet","thread":"run-123","project":"p2","at":134}),
            json!({"$":"MessagePosted","thread":"run-123","msg":"m2","role":"user","text":"ghost","at":135}),
        ];
        let mut live = Model::default();
        let mut raw = String::new();
        for (i, ev) in events.iter().enumerate() {
            let line = ev.to_string();
            raw.push_str(&line);
            raw.push('\n');
            live.apply_line((i + 1) as u32, &line);
            live.assert_secondary_indexes_consistent();
        }
        // Bucket p1 should be gone now that all its threads moved or were deleted
        assert!(!live.threads_by_project.contains_key("p1"));
        assert!(live.threads_by_project.contains_key("p2"));

        std::fs::write(&p, raw).unwrap();
        let s = Store::open(&p).unwrap();
        let built = Model::build(&s).unwrap();
        built.assert_secondary_indexes_consistent();

        // Save checkpoint (unchanged format) and reload: secondary indexes rebuilt cleanly on load
        assert!(built.save(&s).unwrap());
        let mut loaded = Model::load(&s).expect("checkpoint must load");
        loaded.assert_secondary_indexes_consistent();

        // Verify archived flag handling via rebuild_secondary_indexes
        loaded.threads.get_mut("t1").unwrap().archived = true;
        loaded.rebuild_secondary_indexes();
        loaded.assert_secondary_indexes_consistent();
        assert!(!loaded.recent_activity.iter().any(|(_, id)| id == "t1"));

        let _ = std::fs::remove_dir_all(&d);
    }

}
