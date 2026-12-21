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
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;

pub const TOP: u64 = 140737488355328; // Q.top: no bound
pub const LOOKAHEAD: usize = 17;      // Ts.page: 17 more rows than the 32 shown

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ent { pub seq: u32, pub ord: u32 }

#[derive(Debug, Clone, PartialEq)]
pub struct Row { pub seq: u64, pub ord: u64, pub id: String, pub thread: String, pub src: String, pub kind: &'static str, pub role: String, pub akind: String, pub text: String, pub at: u64 }
impl Row {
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
    at: Option<u64>,
}

fn parse_row(ent: Ent, line: &str, cut: bool) -> Result<Row> {
    if let Ok(e) = serde_json::from_str::<RowEv<'_>>(line) {
        let s = |o: Option<Cow<'_, str>>| o.map(Cow::into_owned).unwrap_or_default();
        let at = e.at.unwrap_or(0);
        let (id, kind, role, akind, text) = match &*e.t {
            "MessagePosted" => {
                let p = e.push.filter(|v| v.is_object()).map(|v| format!("push{v}")).unwrap_or_default();
                (s(e.msg), "msg", s(e.role), p, s(e.text))
            }
            "ActivityLogged" => (s(e.act), "act", s(e.tone), s(e.kind), s(e.summary)),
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
            (s("msg"), "msg", s("role"), p, s("text"))
        }
        "ActivityLogged" => (s("act"), "act", s("tone"), s("kind"), s("summary")),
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
    #[serde(borrow)] state: Option<Cow<'a, str>>, count: Option<u64>, archived: Option<bool>,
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

#[derive(Default)]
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
    pub projects: HashMap<String, ProjectMeta>,
    /// Live setting deltas over `disk` (`Some(seq)` = set, `None` = removed). When `disk` is None, holds all settings.
    settings: BTreeMap<String, Option<u32>>,
    /// `MessageDeleted` lines not yet taken out of the indexes: (thread, message id, the delete's own log line). The index holds no ids, so the
    /// message's lines are found in the log (`settle`, right after the lines are applied: every caller that applies lines has the store). Never saved:
    /// a model with one waiting is not checkpointed.
    dead: Vec<(String, String, u32)>,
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
        Some(Model { next_ord: h["next_ord"].as_u64()? as u32, lines: lines as u32, disk: Some(std::sync::Arc::new(disk)), all: vec![], own: HashMap::new(), sent: HashMap::new(), own_mat: HashSet::new(), sent_mat: HashSet::new(),
            folds: meta.folds, threads: meta.threads, projects: meta.projects, settings: BTreeMap::new(), dead: vec![] })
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
            "ProjectCreated" => { self.projects.insert(t(&e.id), ProjectMeta { title: t(&e.title), root: t(&e.root), removed: false }); return }
            "ProjectRemoved" => { if let Some(p) = self.projects.get_mut(&t(&e.id)) { p.removed = true } return }
            "ThreadCreated" => { self.threads.insert(t(&e.id), ThreadMeta { project: t(&e.project), title: t(&e.title), env: t(&e.env), branch: t(&e.branch), worktree: t(&e.worktree),
                provider: t(&e.provider), model: t(&e.model), turn: "idle".into(), created: e.at.unwrap_or(0), activity: e.at.unwrap_or(0), ..Default::default() }); return }
            "ThreadRenamed" => { if let Some(th) = self.threads.get_mut(&t(&e.id)) { th.title = t(&e.title) } return }
            "ThreadProjectSet" => { if let Some(th) = self.threads.get_mut(&t(&e.id)) { th.project = t(&e.project); th.env = "local".into(); th.branch.clear(); th.worktree.clear(); } return }
            "TurnChanged" => { if let Some(th) = self.threads.get_mut(&t(&e.thread)) { th.turn = t(&e.state); th.activity = e.at.unwrap_or(th.activity); th.turn_seq = seq } return }
            "PendingChanged" => { if let Some(th) = self.threads.get_mut(&t(&e.thread)) { th.pending = e.count.unwrap_or(0) } return }
            "SessionSet" => { if let Some(th) = self.threads.get_mut(&t(&e.id)) { th.session = t(&e.session) } return }
            "WorktreeSet" => { if let Some(th) = self.threads.get_mut(&t(&e.id)) { th.branch = t(&e.branch); th.worktree = t(&e.worktree) } return }
            "ProviderSet" => { if let Some(th) = self.threads.get_mut(&t(&e.id)) { th.provider = t(&e.provider); th.model = t(&e.model) } return }
            // an archive is read as a settle (state/mod.rs says why): the thread stays listed
            "ThreadArchived" => return,
            "ThreadDeleted" => { if let Some(th) = self.threads.get_mut(&t(&e.id)) { th.deleted = true } return }
            // a message the person deleted (session/msgdel.rs): its entries leave the thread's pages at `settle`
            "MessageDeleted" => { let (th, msg) = (t(&e.thread), t(&e.msg)); if !th.is_empty() && !msg.is_empty() { self.dead.push((th, msg, seq)) } return }
            _ => return,
        };
        let is_user_msg = &*e.t == "MessagePosted" && e.role.as_deref() == Some("user");
        let is_assistant_msg = &*e.t == "MessagePosted"
            && e.role.as_deref() == Some("assistant")
            && e.text.as_deref().is_some_and(|s| !s.chars().all(|c| matches!(c, ' ' | '\n' | '\r' | '\t')));
        if let Some(th) = self.threads.get_mut(&thread) {
            th.activity = e.at.unwrap_or(th.activity); th.last_entry = id.clone();
            if is_user_msg {
                th.last_user_msg = id.clone();
                push_recent_seq(&mut th.recent_user_seqs, seq);
            } else if is_assistant_msg {
                push_recent_seq(&mut th.recent_assistant_seqs, seq);
            }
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
    /// The log lines (1-based, oldest first) and role of a thread's message by its id: what `message.delete` checks before it writes the delete.
    pub fn message_lines(&self, store: &Store, thread: &str, msg: &str) -> Vec<(u32, String)> {
        Self::hydrate_message_lines(store, &self.read_own(thread), msg)
    }
    /// Pure in-memory pre-check for `has_recent_message`.
    /// Returns `None` when `msg` already matched `last_user_msg` in O(1), or `Some(ents)` (newest-first, up to 128)
    /// to pass to `Model::hydrate_has_recent_message(store, &ents, msg)` outside the `Model` lock.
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

    /// The full row of an entry (text not cut).
    pub fn row(&self, store: &Store, ent: Ent, _thread: &str, cut: bool) -> Result<Row> {
        Self::hydrate_row(store, ent, cut)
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
        TailEntsSnap {
            disk: self.disk.as_ref().map(std::sync::Arc::clone),
            own_disk,
            own_tail: self.own.get(thread).cloned().unwrap_or_default(),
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
    pub fn tail_ents(&self, thread: &str, n: usize) -> Vec<Ent> {
        let own = self.read_own(thread);
        own.iter().rev().take(n).copied().collect()
    }
    /// Hydrate `tail_ents` from `Store` / `RowCache` without holding the `Model` lock.
    pub fn hydrate_tail(store: &Store, ents: &[Ent]) -> Vec<Row> {
        hydrate_rows(store, ents, false).unwrap_or_default()
    }
    /// A thread's (or a log's) newest `n` entries, newest first, their text whole.
    pub fn tail(&self, store: &Store, thread: &str, n: usize) -> Vec<Row> {
        Self::hydrate_tail(store, &self.tail_ents(thread, n))
    }
    /// Snapshot the thread's `own` and `sent` tails (newest-first merged up to `max_ents`) for lock-free context hydration.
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
    pub fn entries(&self) -> u32 { self.next_ord }
    /// A thread's own entries (log line and ordinal), oldest first: for a caller that reads them off the model's lock (kicad/histsteps.rs).
    pub fn own_ents(&self, thread: &str) -> Vec<Ent> { self.read_own(thread) }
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
    pub fn all_ents(&self) -> impl Iterator<Item = Ent> {
        self.merged_all().into_iter().enumerate().map(|(i, s)| Ent { seq: s, ord: i as u32 + 1 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    fn fixtures() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test/hub/fixtures") }
    struct TestStore { s: Store, _t: crate::plat::tmp::TempFile }
    impl std::ops::Deref for TestStore { type Target = Store; fn deref(&self) -> &Store { &self.s } }
    fn store() -> TestStore {
        let _t = crate::plat::tmp::file("model", "pages.jsonl");
        std::fs::copy(fixtures().join("pages.jsonl"), &_t).unwrap();
        let s = Store::open(&_t).unwrap();
        TestStore { s, _t }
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
        for bounded in [false, true] {
            let t = std::time::Instant::now();
            for before in 50000..51000 {
                let page = if bounded { model.data_snap("t", before).resolve().page_picks(before, 32) }
                    else { reference(before) };
                std::hint::black_box(page);
            }
            eprintln!("1000 older pages, bounded={bounded}: {:?}", t.elapsed());
        }
    }

    #[test] fn display_snapshot_work_is_bounded_on_a_long_tool_run() {
        let mut model = Model::default();
        for i in 1..=10000 {
            model.apply_line(i, r#"{"$":"ActivityLogged","thread":"t","act":"a","tone":"tool","kind":"shell"}"#);
        }
        let raw = model.data_snap("t", 0).resolve();
        assert_eq!(raw.own.len(), 2 * (32 + LOOKAHEAD));
        assert_eq!(raw.page_picks(0, 2).ids, [10000, 9999]);
        let snap = model.display_snap("t", 0);
        assert!(snap.entries.own_tail.len() < 400);
        assert!(snap.folds.len() <= DISPLAY_BLOCK * 2);
        let (_, page) = snap.pick(32);
        assert_eq!(page.display.as_ref().unwrap().total, 0);
        assert_eq!(page.below + page.picks.len() as u64, 10000);
        assert_eq!(page.picks.len(), page.ids.len() + LOOKAHEAD);
        for i in 10001..=10050 {
            model.apply_line(i, r#"{"$":"ActivityLogged","thread":"t","act":"a","tone":"tool","kind":"shell"}"#);
            assert_eq!(model.display_snap("t", 0).pick(32).1.ids.last(), page.ids.last());
        }
        for bounded in [false, true] {
            let t = std::time::Instant::now();
            for _ in 0..1000 {
                if bounded { std::hint::black_box(model.display_snap("t", 0).pick(32)); }
                else { std::hint::black_box(model.thread_ents_snap("t", 0).resolve().page_picks(0, 32)); }
            }
            eprintln!("1000 page selections, bounded={bounded}: {:?}", t.elapsed());
        }
    }

    #[test] fn link_from_matches() {
        assert_eq!(link_from("t:t3:c0"), "t3"); assert_eq!(link_from("t:t3"), ""); assert_eq!(link_from("m1"), ""); assert_eq!(link_from("tu1:2"), ""); assert_eq!(link_from("t:"), "");
    }
    #[test] fn latest_context_reverse_merge_stops_early_and_matches_lock_free_hydration() {
        let p = crate::plat::tmp::file("model", "ctx.jsonl");
        let mut log = String::new();
        log.push_str("{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T\",\"at\":1}\n");
        for i in 0..200 {
            log.push_str(&format!("{{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"u{i}\",\"role\":\"user\",\"text\":\"q{i}\",\"at\":{}}}\n", 10 + i * 3));
            log.push_str(&format!("{{\"$\":\"ActivityLogged\",\"thread\":\"t1\",\"act\":\"a{i}\",\"tone\":\"tool\",\"kind\":\"Bash\",\"summary\":\"cmd {i}\",\"at\":{}}}\n", 11 + i * 3));
            log.push_str(&format!("{{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"r{i}\",\"role\":\"assistant\",\"text\":\"ans {i}\",\"at\":{}}}\n", 12 + i * 3));
        }
        std::fs::write(&p, log).unwrap();
        let s = Store::open(&p).unwrap();
        let m = Model::build(&s).unwrap();
        let ctx = m.latest_context(&s, "t1").unwrap();
        assert_eq!(ctx.len(), 3, "stops immediately after newest assistant + tool + user");
        assert_eq!((ctx[0].id.as_str(), ctx[2].id.as_str()), ("r199", "u199"));
        let ents = m.latest_context_ents("t1", 128);
        let ctx2 = Model::hydrate_latest_context(&s, &ents).unwrap();
        assert_eq!(ctx, ctx2);
    }
    // same log, same entries: every row of the JS hub's store.db (seq, ord, id, thread, src, kind, role, akind, text, at)
    #[test] fn history_entries_match_the_store_db() {
        let s = store(); let m = Model::build(&s).unwrap();
        let want: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(fixtures().join("entries.json")).unwrap()).unwrap();
        let got: Vec<Value> = m.all_ents().map(|e| m.row(&s, e, "", false).unwrap().json()).collect();
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(&want) { assert_eq!(g, w); }
    }
    // same log, same pages: ids, counts and rows for every thread at several cursors
    #[test] fn history_pages_match_the_store_db() {
        let s = store(); let m = Model::build(&s).unwrap();
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(fixtures().join("pages.json")).unwrap()).unwrap();
        let mut n = 0;
        for p in doc["pages"].as_array().unwrap() {
            let page = m.page(&s, p["thread"].as_str().unwrap(), p["before"].as_u64().unwrap(), 32).unwrap();
            let ctx = format!("thread {} before {}", p["thread"], p["before"]);
            assert_eq!(json!(page.ids.iter().map(u64::to_string).collect::<Vec<_>>()), p["ids"], "ids {ctx}"); assert_eq!(json!(page.below), p["below"], "below {ctx}"); assert_eq!(json!(page.above), p["above"], "above {ctx}");
            assert_eq!(Value::Array(page.rows.iter().map(Row::json).collect()), p["rows"], "rows {ctx}"); n += 1;
        }
        assert!(n >= 80, "{n} pages compared");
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
    #[test] fn settings_hold_the_latest_value_by_key_and_removal() {
        let t = crate::plat::tmp::file("model-set", "events.jsonl");
        std::fs::write(&t, "{\"$\":\"SettingSet\",\"key\":\"restart.continue\",\"value\":\"on\",\"at\":1}\n{\"$\":\"SettingSet\",\"key\":\"tok.a\",\"value\":\"1\",\"at\":1}\n{\"$\":\"SettingSet\",\"key\":\"restart.continue\",\"value\":\"off\",\"at\":2}\n{\"$\":\"SettingSet\",\"key\":\"tok.a\",\"value\":\"\",\"at\":3}\n").unwrap();
        let s = Store::open(&t).unwrap(); let m = Model::build(&s).unwrap();
        assert_eq!(m.setting_seq("restart.continue"), Some(3)); assert_eq!(m.setting_seq("tok.a"), None); assert_eq!(m.settings_count(), 1);
        assert!(s.get(m.setting_seq("restart.continue").unwrap() as usize - 1).unwrap().contains("\"off\""));
    }
    #[test] fn threads_know_their_last_user_message_and_newest_entry() {
        let s = store(); let m = Model::build(&s).unwrap();
        let t7 = &m.threads["t7"]; assert_eq!(t7.last_user_msg, "u19"); assert_eq!(t7.last_entry, "u19");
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

    #[test] fn lock_free_hydration_helpers_match_model_methods_exactly() {
        let d = crate::plat::tmp::dir("model-lockfree-parity");
        let p = d.join("events.jsonl");
        let mut lines = vec![
            r#"{"$":"ProjectCreated","id":"p1","title":"P","root":"/p1","at":1}"#.to_string(),
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":2}"#.to_string(),
            r#"{"$":"MessagePosted","thread":"t1","msg":"u1","role":"user","text":"initial user prompt","at":3}"#.to_string(),
            r#"{"$":"MessagePosted","thread":"t1","msg":"a1","role":"assistant","text":"initial assistant answer","at":4}"#.to_string(),
        ];
        // Insert 140 activity entries so latest_context exceeds the 128-entry fast window
        for i in 0..140u32 {
            let summary = format!("tool-step-{i}-{}", "x".repeat(600));
            lines.push(json!({"$":"ActivityLogged","thread":"t1","act":format!("act-{i}"),"tone":"tool","kind":"Bash","summary":summary,"at":10 + i}).to_string());
        }
        lines.push(r#"{"$":"MessagePosted","thread":"t1","msg":"u2","role":"user","text":"second user prompt","at":200}"#.to_string());
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();

        let s = Store::open(&p).unwrap();
        let m = Model::open(&s).unwrap();

        // 1. tail_ents + hydrate_tail == tail
        for n in [0usize, 1, 5, 48, 256] {
            let a = m.tail(&s, "t1", n);
            let b = Model::hydrate_tail(&s, &m.tail_ents("t1", n));
            assert_eq!(a.len(), b.len(), "tail len mismatch for n={n}");
            for (ra, rb) in a.iter().zip(b.iter()) {
                assert_eq!(ra.json(), rb.json(), "tail row mismatch for n={n}");
            }
        }

        // 2. hydrate_message_lines == message_lines
        for msg in ["u1", "a1", "u2", "missing"] {
            assert_eq!(
                Model::hydrate_message_lines(&s, &m.own_ents("t1"), msg),
                m.message_lines(&s, "t1", msg),
                "message_lines parity for {msg}"
            );
        }

        // 3. recent_message_ents + hydrate_has_recent_message == has_recent_message
        for msg in ["", "u2", "a1", "u1", "missing"] {
            let expected = m.has_recent_message(&s, "t1", msg);
            let actual = match m.recent_message_ents("t1", msg) {
                None => true,
                Some(ents) => Model::hydrate_has_recent_message(&s, &ents, msg),
            };
            assert_eq!(actual, expected, "has_recent_message parity for {msg:?}");
        }

        // 4. latest_context_ents(usize::MAX) + hydrate_latest_context == latest_context (even past 128 entries)
        let ctx_a = m.latest_context(&s, "t1").unwrap();
        let ctx_b = Model::hydrate_latest_context(&s, &m.latest_context_ents("t1", usize::MAX)).unwrap();
        assert_eq!(ctx_a.len(), ctx_b.len(), "latest_context len mismatch");
        for (ra, rb) in ctx_a.iter().zip(ctx_b.iter()) {
            assert_eq!(ra.json(), rb.json(), "latest_context row mismatch");
        }
        assert!(ctx_b.iter().any(|r| r.id == "a1"), "found assistant reply beyond 128 activities");
        assert!(ctx_b.iter().any(|r| r.id == "u2"), "found newest user prompt");

        // 5. hydrate_row == row (both cut=true and cut=false)
        let ent = m.own_ents("t1")[2];
        for cut in [true, false] {
            let ra = m.row(&s, ent, "t1", cut).unwrap();
            let rb = Model::hydrate_row(&s, ent, cut).unwrap();
            assert_eq!(ra.json(), rb.json(), "row parity cut={cut}");
        }
    }

    #[test]
    fn setting_seq_or_disk_resolves_ram_and_returns_disk_arc_off_lock() {
        let dir = crate::plat::tmp::dir("model-disk-setting-offlock");
        let log_path = dir.join("events.jsonl");
        let s = Store::open(&log_path).unwrap();
        let mut lines = Vec::new();
        for i in 0..80 {
            lines.push(format!(r#"{{"$":"SettingSet","key":"k.{i:03}","value":"v{i}","at":{}}}"#, i + 1));
        }
        let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        s.append_many(&line_refs).unwrap();
        let m = Model::build(&s).expect("build model");
        assert!(m.save(&s).expect("save checkpoint"), "checkpoint saved");
        let mut loaded = Model::load(&s).expect("checkpoint loaded");
        // Disk-backed key returns Err(Arc<DiskModel>) so caller can drop model.read() before pread.
        match loaded.setting_seq_or_disk("k.042") {
            Err(disk) => {
                assert_eq!(disk.setting_seq("k.042"), Some(43));
                assert_eq!(disk.setting_seq("k.missing"), None);
            }
            Ok(v) => panic!("expected Err(Arc<DiskModel>) for disk-backed key, got Ok({v:?})"),
        }
        // RAM-overridden key resolves directly in memory without touching DiskModel.
        loaded.apply_line(81, r#"{"$":"SettingSet","key":"k.042","value":"v42-new","at":100}"#);
        assert!(matches!(loaded.setting_seq_or_disk("k.042"), Ok(Some(81))));
        // Cleared key resolves to Ok(None) in RAM without touching DiskModel.
        loaded.apply_line(82, r#"{"$":"SettingSet","key":"k.042","value":"","at":101}"#);
        assert!(matches!(loaded.setting_seq_or_disk("k.042"), Ok(None)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_snapshot_resolves_disk_and_ram_off_lock() {
        let dir = crate::plat::tmp::dir("model-settings-snap-offlock");
        let log_path = dir.join("events.jsonl");
        let s = Store::open(&log_path).unwrap();
        let mut lines = Vec::new();
        for i in 0..40 {
            lines.push(format!(r#"{{"$":"SettingSet","key":"p.{i:02}","value":"v{i}","at":{}}}"#, i + 1));
        }
        lines.push(r#"{"$":"SettingSet","key":"exact.one","value":"e1","at":50}"#.to_string());
        let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        s.append_many(&line_refs).unwrap();
        let m = Model::build(&s).expect("build model");
        assert!(m.save(&s).expect("save checkpoint"));
        let mut loaded = Model::load(&s).expect("load checkpoint");
        // Apply RAM override, RAM addition, and RAM deletion over disk checkpoint.
        loaded.apply_line(42, r#"{"$":"SettingSet","key":"p.05","value":"v5-new","at":60}"#);
        loaded.apply_line(43, r#"{"$":"SettingSet","key":"p.99","value":"v99","at":61}"#);
        loaded.apply_line(44, r#"{"$":"SettingSet","key":"p.10","value":"","at":62}"#);
        let snap = loaded.settings_snapshot(&["p."], &["exact.one", "exact.missing"]);
        // Drop model borrow before resolving disk preads.
        let expected: BTreeMap<String, u32> = loaded.settings_with_prefix("p.").collect();
        let expected_exact = loaded.setting_seq("exact.one");
        drop(loaded);
        let got = snap.resolve_seqs();
        for (k, seq) in &expected {
            assert_eq!(got.get(k), Some(seq), "prefix mismatch for {k}");
        }
        assert_eq!(got.get("p.05"), Some(&42));
        assert_eq!(got.get("p.99"), Some(&43));
        assert!(!got.contains_key("p.10"), "cleared key must be absent");
        assert_eq!(got.get("exact.one"), expected_exact.as_ref());
        assert!(!got.contains_key("exact.missing"));
        // Verify batch DiskModel::setting_seqs matches per-key setting_seq across many keys and blocks.
        let probe_keys: Vec<String> = (0..40).step_by(3).map(|i| format!("p.{i:02}"))
            .chain(["exact.one".to_string(), "exact.missing".to_string(), "a.before.all".to_string(), "z.after.all".to_string()])
            .collect();
        let disk = Model::load(&s).expect("reload").disk.expect("disk model");
        let mut batch_out = BTreeMap::new();
        disk.setting_seqs(&probe_keys, &mut batch_out);
        for k in &probe_keys {
            assert_eq!(batch_out.get(k).copied(), disk.setting_seq(k), "setting_seqs parity mismatch for {k}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_prefix_100k_scale_sub_ms_and_parity() {
        let mut m = Model::default();
        for i in 0..105_000u32 {
            let k = if i < 12 {
                format!("account.limit.k{i:02}")
            } else {
                format!("z.bulk.{i:06}")
            };
            m.settings.insert(k, Some(i + 1));
        }
        let t0 = std::time::Instant::now();
        let snap = m.settings_snapshot(&["account.limit."], &["z.bulk.050000"]);
        let snap_us = t0.elapsed().as_micros();
        let got = snap.resolve_seqs();
        let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let expected: BTreeMap<String, u32> = m.settings_with_prefix("account.limit.").collect();
        assert_eq!(expected.len(), 12);
        for (k, seq) in &expected {
            assert_eq!(got.get(k), Some(seq));
        }
        assert_eq!(got.get("z.bulk.050000"), Some(&50_001));
        eprintln!("MODEL_SETTINGS_105K_BENCH: snapshot={snap_us}us total={total_ms:.3}ms");
        assert!(total_ms < 5.0, "105k prefix scan must be O(log N + K), took {total_ms:.2}ms");
    }

    #[test]
    fn thread_ents_snap_parity_with_page_picks_and_latest_context() {
        let s = store();
        let m0 = Model::open(&s).unwrap();
        assert!(m0.save(&s).unwrap());
        let loaded = Model::load(&s).expect("checkpoint loaded");
        for &(th, before) in &[("t1", 0u64), ("t1", 10u64), ("t2", 0u64), ("t3", 0u64)] {
            let direct = loaded.page_picks(th, before, 32);
            let direct_ctx = loaded.latest_context_ents(th, 128);
            let snap = loaded.thread_ents_snap(th, before);
            let resolved = snap.resolve();
            let got = resolved.page_picks(before, 32);
            let got_ctx = resolved.latest_context_ents(128);
            assert_eq!(got.ids, direct.ids, "ids mismatch for {th} before={before}");
            assert_eq!(got.below, direct.below, "below mismatch for {th} before={before}");
            assert_eq!(got.above, direct.above, "above mismatch for {th} before={before}");
            assert_eq!(got.picks.len(), direct.picks.len());
            assert_eq!(got_ctx.len(), direct_ctx.len());
            if let Some(oldest) = got.picks.iter().min_by_key(|e| e.ord).copied() {
                let older_direct = loaded.page_picks(th, oldest.ord as u64, 32);
                let older_got = resolved.page_picks_before_ent(oldest, 32);
                assert_eq!(older_got.ids, older_direct.ids, "older_picks mismatch for {th}");
                assert_eq!(older_got.below, older_direct.below);
                assert_eq!(older_got.above, older_direct.above);
            }
        }
    }

    #[test]
    fn own_ents_snap_matches_own_ents_and_avoids_pread_under_lock_bench() {
        let dir = crate::plat::tmp::dir("model-own-ents-snap");
        let s = Store::open(&dir.join("events.jsonl")).unwrap();
        let mut lines = vec![
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":1}).to_string(),
        ];
        for i in 0..5000u64 {
            lines.push(json!({"$":"MessagePosted","thread":"t1","msg":format!("m{i}"),"role":"user","text":"x","at":10 + i}).to_string());
        }
        let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        s.append_many(&line_refs).unwrap();
        let m0 = Model::build(&s).unwrap();
        assert!(m0.save(&s).unwrap());
        let mut loaded = Model::load(&s).expect("checkpoint loaded");
        assert!(loaded.disk.is_some());
        // Append 200 RAM-tail entries after checkpoint so both disk + RAM paths are exercised.
        let mut tail_lines = Vec::new();
        for i in 5000..5200u64 {
            tail_lines.push(json!({"$":"MessagePosted","thread":"t1","msg":format!("m{i}"),"role":"user","text":"y","at":10 + i}).to_string());
        }
        let start_seq = s.len();
        let tail_refs: Vec<&str> = tail_lines.iter().map(String::as_str).collect();
        s.append_many(&tail_refs).unwrap();
        for (i, line) in tail_lines.iter().enumerate() {
            loaded.apply_line((start_seq + i + 1) as u32, line);
        }

        let t_direct = std::time::Instant::now();
        let direct = loaded.own_ents("t1");
        let direct_us = t_direct.elapsed().as_micros();

        let t_snap = std::time::Instant::now();
        let snap = loaded.own_ents_snap("t1");
        let snap_us = t_snap.elapsed().as_micros();
        let got = snap.read();
        let total_us = t_snap.elapsed().as_micros();

        assert_eq!(got.len(), 5200);
        assert_eq!(got, direct);
        eprintln!("MODEL_OWN_ENTS_SNAP_BENCH (5200 ents): direct_under_lock={direct_us}us snap_under_lock={snap_us}us total_off_lock={total_us}us");

        // Also verify parity after MessageDeleted materializes `own` into RAM (`own_mat`).
        let del = json!({"$":"MessageDeleted","thread":"t1","msg":"m10","role":"user","at":99999}).to_string();
        let seq = s.len() + 1;
        s.append(&del).unwrap();
        loaded.apply_line(seq as u32, &del);
        loaded.settle(&s);
        assert_eq!(loaded.own_ents_snap("t1").read(), loaded.own_ents("t1"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn snapshot_for_save_matches_prepare_save_and_unblocks_writers_bench() {
        let dir = crate::plat::tmp::dir("model-snapshot-for-save");
        let s = Store::open(&dir.join("events.jsonl")).unwrap();
        let n_threads = 2_000usize;
        let n_settings = 10_000usize;
        let mut lines = Vec::with_capacity(n_threads * 4 + n_settings + 2);
        lines.push(json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/tmp/p1","at":1}).to_string());
        for i in 0..n_threads {
            let th = format!("t-{i:04}");
            lines.push(json!({"$":"ThreadCreated","id":th,"project":"p1","title":format!("Thread {i}"),"at":10 + i as u64}).to_string());
            lines.push(json!({"$":"MessagePosted","thread":th,"msg":format!("m-{i}-0"),"role":"user","text":"hello","at":100 + i as u64}).to_string());
            lines.push(json!({"$":"MessagePosted","thread":th,"msg":format!("m-{i}-1"),"role":"assistant","text":"world","at":200 + i as u64}).to_string());
        }
        for i in 0..n_settings {
            lines.push(json!({"$":"SettingSet","key":format!("k.{i:05}"),"value":format!("v-{i}"),"at":50_000 + i as u64}).to_string());
        }
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        s.append_many(&refs).unwrap();

        // Persist fmt-2 checkpoint and reload disk-backed so `DiskModel` preads are exercised.
        let m0 = Model::build(&s).unwrap();
        assert!(m0.save(&s).unwrap());
        let mut loaded = Model::load(&s).expect("disk-backed model loaded");
        assert!(loaded.disk.is_some());

        // Add RAM tail deltas (messages, settings, and a MessageDeleted that materializes `own_mat`).
        let mut tail = Vec::new();
        for i in 0..100usize {
            let th = format!("t-{i:04}");
            tail.push(json!({"$":"MessagePosted","thread":th,"msg":format!("m-tail-{i}"),"role":"user","text":"tail","at":90_000 + i as u64}).to_string());
            tail.push(json!({"$":"SettingSet","key":format!("k.{i:05}"),"value":format!("v-updated-{i}"),"at":91_000 + i as u64}).to_string());
        }
        tail.push(json!({"$":"MessageDeleted","thread":"t-0000","msg":"m-0-0","role":"user","at":99_000}).to_string());
        let start_seq = s.len();
        let tail_refs: Vec<&str> = tail.iter().map(String::as_str).collect();
        s.append_many(&tail_refs).unwrap();
        for (i, line) in tail.iter().enumerate() {
            loaded.apply_line((start_seq + i + 1) as u32, line);
        }
        loaded.settle(&s);
        let total = s.len();

        // 1. Byte-for-byte parity between `prepare_save` and `snapshot_for_save` + `into_save`.
        let t_old = std::time::Instant::now();
        let old_save = loaded.prepare_save(total).unwrap().expect("old prepare_save");
        let old_lock_us = t_old.elapsed().as_micros();
        assert!(old_save.write(&s).unwrap());
        let expected_bytes = std::fs::read(Model::path(&s)).unwrap();

        let t_snap = std::time::Instant::now();
        let snap = loaded.snapshot_for_save(total).expect("snapshot_for_save");
        let snap_lock_us = t_snap.elapsed().as_micros();
        let new_save = snap.into_save().unwrap();
        let into_save_us = t_snap.elapsed().as_micros().saturating_sub(snap_lock_us);
        assert!(new_save.write(&s).unwrap());
        let actual_bytes = std::fs::read(Model::path(&s)).unwrap();
        assert_eq!(actual_bytes, expected_bytes, "ckpt/model.bin must be byte-for-byte identical");

        // 2. Concurrent writer wait during off-lock `into_save()` vs under-lock `prepare_save()`.
        let rw = std::sync::Arc::new(tokio::sync::RwLock::new(loaded));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let rw_w = rw.clone();
        let stop_w = stop.clone();
        let writer = tokio::spawn(async move {
            let mut max_wait_us = 0u128;
            let mut acquires = 0u32;
            while !stop_w.load(std::sync::atomic::Ordering::Relaxed) {
                let t = std::time::Instant::now();
                let _g = rw_w.write().await;
                let w = t.elapsed().as_micros();
                if w > max_wait_us { max_wait_us = w; }
                drop(_g);
                acquires += 1;
                tokio::time::sleep(std::time::Duration::from_micros(200)).await;
            }
            (max_wait_us, acquires)
        });
        // Run 3 off-lock snapshot + into_save rounds while the writer hammers `write().await`.
        for _ in 0..3 {
            let rw_c = rw.clone();
            tokio::task::spawn_blocking(move || {
                let snap = {
                    let g = rw_c.blocking_read();
                    g.snapshot_for_save(total).unwrap()
                };
                let _save = snap.into_save().unwrap();
            }).await.unwrap();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let (max_writer_wait_us, writer_acquires) = writer.await.unwrap();
        eprintln!(
            "MODEL_CKPT_BENCH (threads={n_threads}, settings={n_settings}): old_prepare_save_lock={old_lock_us}us new_snapshot_lock={snap_lock_us}us off_lock_into_save={into_save_us}us concurrent_writer_max_wait={max_writer_wait_us}us (acquires={writer_acquires})"
        );
        assert!(writer_acquires > 0);
        // Under-lock snapshot must be much shorter than full prepare_save (which serializes + preads).
        assert!(snap_lock_us < old_lock_us, "snapshot_for_save ({snap_lock_us}us) must be faster under lock than prepare_save ({old_lock_us}us)");
    }

    #[test]
    fn hydrate_latest_context_progressive_chunking_and_recent_assistant_seqs_parity() {
        let p = crate::plat::tmp::file("model", "progressive-ctx.jsonl");
        let mut lines = vec![
            r#"{"$":"ProjectCreated","id":"p1","title":"P","root":"/p1","at":1}"#.to_string(),
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":2}"#.to_string(),
            r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"T2","at":3}"#.to_string(),
            r#"{"$":"MessagePosted","thread":"t1","msg":"u1","role":"user","text":"build the board","at":4}"#.to_string(),
            r#"{"$":"MessagePosted","thread":"t1","msg":"a1","role":"assistant","text":"starting layout","at":5}"#.to_string(),
        ];
        // 3,000 tool activities between (u1, a1) and the tail
        for i in 0..3000u32 {
            lines.push(format!(
                r#"{{"$":"ActivityLogged","thread":"t1","act":"act{i}","tone":"tool","kind":"Bash","summary":"step {i}","at":{}}}"#,
                10 + i
            ));
        }
        // A whitespace-only assistant message at the tail must NOT be indexed in recent_assistant_seqs
        lines.push(r#"{"$":"MessagePosted","thread":"t1","msg":"a_blank","role":"assistant","text":"  \n\t ","at":4000}"#.to_string());
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();

        let s = Store::open(&p).unwrap();
        let mut m = Model::build(&s).unwrap();

        assert_eq!(m.recent_user_seqs("t1"), vec![4]);
        assert_eq!(m.recent_assistant_seqs("t1"), vec![5], "blank assistant message must not be indexed");

        // Progressive chunking on 3,000+ entries must match latest_context exactly and take <= 10 get_many calls (vs ~188 with chunks(16))
        let all_ents = m.latest_context_ents("t1", usize::MAX);
        assert_eq!(all_ents.len(), 3003);
        s.reset_get_many_calls();
        let ctx_hydrated = Model::hydrate_latest_context(&s, &all_ents).unwrap();
        let calls = s.get_many_calls();
        assert!(calls <= 10, "progressive chunking must take <= 10 store.get_many calls on 3,003 entries (got {calls})");
        let ctx_direct = m.latest_context(&s, "t1").unwrap();
        assert_eq!(ctx_hydrated, ctx_direct);
        assert_eq!(ctx_hydrated.last().unwrap().id, "u1");
        assert!(ctx_hydrated.iter().any(|r| r.id == "a1"));

        // Cross-thread sent assistant message updates recent_assistant_seqs on sender thread t1
        let sent_line = r#"{"$":"MessagePosted","thread":"t2","msg":"t:t1:sent_a2","role":"assistant","text":"reply from t2","at":4001}"#;
        s.append(sent_line).unwrap();
        let sent_seq = s.len() as u32;
        m.apply_line(sent_seq, sent_line);
        assert_eq!(m.recent_assistant_seqs("t1"), vec![sent_seq, 5]);

        // MessageDeleted prunes recent_assistant_seqs on both t2 and sender thread t1
        let del_line = r#"{"$":"MessageDeleted","thread":"t2","msg":"t:t1:sent_a2","at":4002}"#;
        s.append(del_line).unwrap();
        let del_seq = s.len() as u32;
        m.apply_line(del_seq, del_line);
        m.settle(&s);
        assert_eq!(m.recent_assistant_seqs("t1"), vec![5]);
        assert!(m.recent_assistant_seqs("t2").is_empty());

        // Checkpoint round-trip preserves recent_assistant_seqs and older checkpoints without the field deserialize cleanly
        assert!(m.save(&s).unwrap());
        let loaded = Model::load(&s).expect("loads saved checkpoint");
        assert_eq!(loaded.recent_user_seqs("t1"), vec![4]);
        assert_eq!(loaded.recent_assistant_seqs("t1"), vec![5]);
        let old_meta: ThreadMeta = serde_json::from_str(
            r#"{"project":"p1","title":"T","env":"","branch":"","worktree":"","provider":"","model":"","session":"","last_user_msg":"","last_entry":"","turn":"idle","pending":0,"created":0,"activity":0,"archived":false,"deleted":false}"#
        ).expect("pre-recent_assistant_seqs ThreadMeta must deserialize");
        assert!(old_meta.recent_assistant_seqs.is_empty());
    }
}
