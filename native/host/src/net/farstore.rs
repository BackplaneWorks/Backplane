//! The mirrors of the owner's other machines, one per link, kept outside `events.jsonl` and `Model` (hub reads
//! and writes that log: a mirror there would fold as local ids). Per link under `<home>/far/`:
//!
//! * `<link>.jsonl` — hub's own mirror format, so either hub reads it: a header `{"epoch":..,"tail":0}`, then
//!   each batch taken as its items `{"n":..,"c":..}` (the change as its owner numbers it, ids its own) and a
//!   `{"head":n}` line. Discard an unfinished batch on open, before replay or refetch.
//! * `<link>.events` — derived from the items: each change renamed into this hub's ids (`far::change`, with
//!   `Origin.show`), one `Store` and one `Model` per link, so a page of a mirrored thread is `Model::page` over
//!   the mirror's own store. Reused across restarts when validated by `<link>.meta.json`.
//! * `<link>.meta.json`, `<link>.model.bin`, `<link>.ckpt.json` — atomic sidecar metadata & checkpoints so warm
//!   restarts skip rewriting `<link>.events` and skip scanning it for `Model`, `World`, and `replay_events` (whose list stays
//!   on disk: the checkpoint and the events after it, read when the presenter needs them again).
//!   Anything missing, corrupt, truncated, or from another epoch cleanly falls back to rebuilding from `<link>.jsonl`.
//!
//! `FarStore` is the hub's `api::FarView`: sidebar rows come from `fold_mirror` (the presenter), pages from here.
use super::{far::{self, Got, Item}, origin};
use crate::{api::FarView, ckpt, model::{Model, Page, Row}, store::Store};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, RwLock,
    },
};

const FAR_META_VERSION: u64 = 1;
const FAR_CKPT_VERSION: u64 = 1;
const LINK_EXTS: [&str; 5] = ["jsonl", "events", "meta.json", "model.bin", "ckpt.json"];

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct FarMeta {
    v: u64,
    epoch: String,
    head: u64,
    items_len: usize,
    items_bytes: u64,
    items_fp: u64,
    events_len: usize,
    events_bytes: u64,
    events_fp: u64,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct FarCkpt {
    v: u64,
    bots_stamp: u64,
    events_len: usize,
    events_fp: u64,
    bots: crate::bots::world::World,
    replay: Vec<Value>,
}
/// `FarCkpt` as it is written: the same fields in the same order, borrowed (the replay list is not copied to save it).
#[derive(serde::Serialize)]
struct FarCkptRef<'a> {
    v: u64,
    bots_stamp: u64,
    events_len: usize,
    events_fp: u64,
    bots: &'a crate::bots::world::World,
    replay: Vec<&'a Value>,
}

/// Accumulator for `FarStore::replay_events`: every event except message/activity history,
/// plus the latest `MessagePosted` per thread, in log order.
#[derive(Default)]
struct ReplayAcc {
    all: Vec<Option<Value>>,
    last: HashMap<String, usize>,
    tombstones: usize,
}

impl ReplayAcc {
    fn from_events(events: Vec<Value>) -> Self {
        let mut acc = Self { all: Vec::with_capacity(events.len()), last: HashMap::new(), tombstones: 0 };
        for e in events {
            acc.push_value(e);
        }
        acc
    }
    fn push_line(&mut self, l: &str) {
        const SKIP: [&str; 5] = [
            "\"$\":\"MessageFrom\"",
            "\"$\":\"ActivityLogged\"",
            "\"$\":\"TodosChanged\"",
            "\"$\":\"TodosSet\"",
            "\"$\":\"WorkSet\"",
        ];
        if !l.contains("\"$\":\"MessagePosted\"") && SKIP.iter().any(|k| l.contains(k)) {
            return;
        }
        let Ok(e) = serde_json::from_str::<Value>(l) else { return };
        self.push_value(e);
    }
    fn push_value(&mut self, e: Value) {
        match e["$"].as_str().unwrap_or("") {
            "MessageFrom" | "ActivityLogged" | "TodosChanged" | "TodosSet" | "WorkSet" => return,
            "MessagePosted" => {
                let th = e["thread"].as_str().unwrap_or("").to_string();
                if let Some(&old) = self.last.get(&th) {
                    self.all[old] = None;
                    self.tombstones += 1;
                }
                self.last.insert(th, self.all.len());
            }
            _ => {}
        }
        self.all.push(Some(e));
        if self.tombstones > 256 && self.tombstones * 2 >= self.all.len() {
            self.compact();
        }
    }
    fn compact(&mut self) {
        let mut compacted = Vec::with_capacity(self.all.len().saturating_sub(self.tombstones));
        self.last.clear();
        for item in self.all.drain(..) {
            if let Some(e) = item {
                if e["$"].as_str() == Some("MessagePosted") {
                    let th = e["thread"].as_str().unwrap_or("").to_string();
                    self.last.insert(th, compacted.len());
                }
                compacted.push(Some(e));
            }
        }
        self.all = compacted;
        self.tombstones = 0;
    }
    fn events(&self) -> Vec<&Value> { self.all.iter().flatten().collect() }
    fn into_events(self) -> Vec<Value> { self.all.into_iter().flatten().collect() }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct LoadStats {
    rebuilt_events: bool,
    items_scanned: usize,
    events_scanned: usize,
}

/// Maximum cached `(thread, cap)` newest-page entries per linked machine.
const HOT_CACHE_CAP: usize = 256;
type Tip = (usize, u32, usize, u32);

#[cfg(test)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub invalidations: u64,
    pub prefetches: u64,
}

#[derive(Default)]
struct CacheCounters {
    hits: AtomicU64,
    misses: AtomicU64,
    invalidations: AtomicU64,
    prefetches: AtomicU64,
}
impl CacheCounters {
    #[cfg(test)]
    fn snapshot(&self) -> CacheStats {
        CacheStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            invalidations: self.invalidations.load(Ordering::Relaxed),
            prefetches: self.prefetches.load(Ordering::Relaxed),
        }
    }
}

struct CachedPage {
    tip: Tip,
    page: Page,
    used: u64,
}

#[derive(Default)]
struct HotPageCache {
    tick: u64,
    entries: HashMap<(String, usize), CachedPage>,
}
impl HotPageCache {
    fn get(&mut self, thread: &str, cap: usize, tip: Tip) -> Option<Page> {
        let key = (thread.to_string(), cap);
        let entry = self.entries.get_mut(&key)?;
        if entry.tip != tip {
            self.entries.remove(&key);
            return None;
        }
        self.tick += 1;
        entry.used = self.tick;
        Some(entry.page.clone())
    }
    fn has_fresh(&self, thread: &str, cap: usize, tip: Tip) -> bool {
        self.entries
            .get(&(thread.to_string(), cap))
            .is_some_and(|e| e.tip == tip)
    }
    fn put(&mut self, thread: &str, cap: usize, tip: Tip, page: Page) {
        let key = (thread.to_string(), cap);
        if self.entries.len() >= HOT_CACHE_CAP && !self.entries.contains_key(&key) {
            if let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.used)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&victim);
            }
        }
        self.tick += 1;
        let used = self.tick;
        self.entries.insert(key, CachedPage { tip, page, used });
    }
    fn invalidate_thread(&mut self, thread: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|(t, _), _| t != thread);
        before.saturating_sub(self.entries.len())
    }
    fn clear(&mut self) -> usize {
        let n = self.entries.len();
        self.entries.clear();
        n
    }
}

/// Extract the mirrored thread id touched by a renamed event, if any.
fn touched_thread(e: &Value) -> Option<&str> {
    let kind = e["$"].as_str()?;
    let key = match kind {
        "ThreadCreated" | "ThreadRenamed" | "ThreadProjectSet" | "ThreadSettled"
        | "ThreadUnsettled" | "ThreadWoke" | "ThreadArchived" | "ThreadPinned"
        | "ThreadForked" | "ThreadDeleted" | "ModesSet" | "ProviderSet"
        | "ThreadParentSet" | "ThreadLaunched" => "id",
        "MessagePosted" | "MessageFrom" | "TurnChanged" | "PendingChanged"
        | "ActivityLogged" | "TurnQueued" | "QueueTaken" | "QueueEdited"
        | "QueueRemoved" | "QueueMoved" | "QueueTakenOne" | "TodosChanged"
        | "TodosSet" | "WorkSet" | "AskOpened" => "thread",
        _ => return None,
    };
    e[key].as_str().filter(|s| !s.is_empty())
}

static NEXT_MIRROR_ID: AtomicU64 = AtomicU64::new(1);

fn mirror_cache_key_path(events_path: &Path) -> PathBuf {
    let id = NEXT_MIRROR_ID.fetch_add(1, Ordering::Relaxed);
    events_path.with_extension(format!("events.{id}"))
}

/// One mirror. The writer (epoch, head, the items file) is behind its own lock, held through the fsyncs of `take` and
/// nothing else; the derived events store is read without any lock (`Store` readers never wait for a writer); the
/// `Model` has a read-write lock held only to apply or to read an index. So a view of a mirrored thread never waits for a
/// disk write, and one link never waits for another.
struct Mirror {
    w: Mutex<Writer>,
    cache_key_path: PathBuf,
    events: Store,
    model: RwLock<Model>,
    bots: RwLock<crate::bots::world::World>,
    pages: Mutex<HotPageCache>,
    /// What `load` folded, for the one replay that follows a start; none after it (`replay_events` reads the disk then).
    replay: Mutex<Option<ReplayAcc>>,
    /// How far the views were given this mirror (`FarStore::behind`). Written with the hub's mirror gate held.
    shown: AtomicU64,
    #[cfg(test)]
    load_stats: LoadStats,
}
struct Writer { epoch: String, head: u64, items: Store }
pub struct FarStore {
    dir: PathBuf,
    m: RwLock<HashMap<String, Arc<Mirror>>>,
    stats: CacheCounters,
}

/// What a batch did: the new head, whether a gap came first, the renamed events for the presenter, and the thread ids touched.
/// `reset`: the epoch changed and the mirror started over: the presenter must forget the link's old rows first (`Fr.forget`).
pub struct Taken { pub got: Got, pub events: Vec<Value>, pub reset: bool, pub touched: Vec<String> }

fn safe(link: &str) -> bool { super::botnet::safe(link) }
fn path(dir: &Path, link: &str, ext: &str) -> PathBuf { dir.join(format!("{link}.{ext}")) }
/// Fr.epoch.changed: a new, different epoch means another history.
pub fn epoch_changed(old: &str, new: &str) -> bool { !new.is_empty() && old != new }
fn rename(link: &str, c: &Value) -> Option<Value> { far::change(link, c, &origin::show) }
fn file_len(p: &Path) -> u64 { std::fs::metadata(p).map(|m| m.len()).unwrap_or(0) }

fn save_meta(dir: &Path, link: &str, epoch: &str, head: u64, items: &Store, events: &Store) {
    let items_len = items.len();
    let events_len = events.len();
    let meta = FarMeta {
        v: FAR_META_VERSION,
        epoch: epoch.to_string(),
        head,
        items_len,
        items_bytes: file_len(items.path()),
        items_fp: ckpt::fingerprint(items, items_len),
        events_len,
        events_bytes: file_len(events.path()),
        events_fp: ckpt::fingerprint(events, events_len),
    };
    if let Ok(bytes) = serde_json::to_vec(&meta) {
        let _ = ckpt::write_atomic(&path(dir, link, "meta.json"), &[&bytes]);
    }
}

fn load_meta(dir: &Path, link: &str) -> Option<FarMeta> {
    let bytes = std::fs::read(path(dir, link, "meta.json")).ok()?;
    let meta: FarMeta = serde_json::from_slice(&bytes).ok()?;
    if meta.v != FAR_META_VERSION { return None }
    Some(meta)
}

fn save_ckpt(dir: &Path, link: &str, events: &Store, bots: &crate::bots::world::World, replay: &ReplayAcc) {
    let events_len = events.len();
    let c = FarCkptRef {
        v: FAR_CKPT_VERSION,
        bots_stamp: ckpt::stamps::BOTS,
        events_len,
        events_fp: ckpt::fingerprint(events, events_len),
        bots,
        replay: replay.events(),
    };
    if let Ok(bytes) = serde_json::to_vec(&c) {
        let _ = ckpt::write_atomic(&path(dir, link, "ckpt.json"), &[&bytes]);
    }
}

fn load_ckpt(dir: &Path, link: &str, events: &Store) -> Option<FarCkpt> {
    let bytes = std::fs::read(path(dir, link, "ckpt.json")).ok()?;
    let c: FarCkpt = serde_json::from_slice(&bytes).ok()?;
    if c.v != FAR_CKPT_VERSION
        || c.bots_stamp != ckpt::stamps::BOTS
        || c.events_len > events.len()
        || c.events_fp != ckpt::fingerprint(events, c.events_len)
        || c.bots.seen() != c.events_len
    {
        return None;
    }
    Some(c)
}
fn try_load_ckpt(dir: &Path, link: &str, events: &Store) -> Option<FarCkpt> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_ckpt(dir, link, events))).unwrap_or(None)
}

/// Only a head followed by a newline commits its batch. Without it, complete item
/// lines would replay here and again when the owner resends from the previous head.
/// Walk back to that head or to the epoch header if the first batch was interrupted.
fn committed_end(mut pos: u64, mut read: impl FnMut(&mut [u8], u64) -> std::io::Result<()>) -> std::io::Result<u64> {
    fn boundary(line: &mut [u8]) -> bool {
        line.reverse();
        // The owner can send large messages. Skip decoding ordinary item rows.
        if line.starts_with(br#"{"n":"#) { return false }
        serde_json::from_slice::<Value>(line).is_ok_and(|o| o["head"].is_u64() || o["epoch"].is_string())
    }

    let mut block = [0; 4096];
    let mut line = Vec::new();
    let mut end = 0;
    while pos > 0 {
        let n = pos.min(block.len() as u64) as usize;
        pos -= n as u64;
        read(&mut block[..n], pos)?;
        for i in (0..n).rev() {
            if block[i] == b'\n' {
                if end != 0 && boundary(&mut line) { return Ok(end) }
                line.clear();
                end = pos + i as u64 + 1;
            } else if end != 0 { // ignore bytes after the final newline
                line.push(block[i]);
            }
        }
    }
    Ok(if end != 0 && boundary(&mut line) { end } else { 0 })
}

/// Repair before Store indexes the lines or either load path trusts a checkpoint.
fn open_items(path: &Path) -> anyhow::Result<Store> {
    use crate::plat::fs::FileExt;
    let file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let len = file.metadata()?.len();
    let keep = committed_end(len, |buf, off| file.read_exact_at(buf, off))?;
    if keep < len {
        file.set_len(keep)?;
        file.sync_data()?;
    }
    drop(file);
    Store::open(path)
}

impl Mirror {
    fn fresh(dir: &Path, link: &str, epoch: &str) -> anyhow::Result<Mirror> {
        for e in LINK_EXTS { let _ = std::fs::remove_file(path(dir, link, e)); }
        let items = Store::open(&path(dir, link, "jsonl"))?;
        items.append(&json!({"epoch": epoch, "tail": 0}).to_string())?;
        let events = Store::open(&path(dir, link, "events"))?;
        save_meta(dir, link, epoch, 0, &items, &events);
        Ok(Mirror {
            w: Mutex::new(Writer { epoch: epoch.into(), head: 0, items }),
            cache_key_path: mirror_cache_key_path(events.path()),
            events,
            model: RwLock::new(Model::default()),
            bots: Default::default(),
            pages: Default::default(),
            replay: Default::default(),
            shown: AtomicU64::new(0),
            #[cfg(test)]
            load_stats: LoadStats::default(),
        })
    }
    /// Read a mirror back: reuse `<link>.events` and sidecar checkpoints when valid, incrementally
    /// process any appended tail, or cleanly fall back to a single-pass rebuild from `<link>.jsonl`.
    fn load(dir: &Path, link: &str) -> anyhow::Result<Mirror> {
        let items = open_items(&path(dir, link, "jsonl"))?;
        let items_bytes = file_len(items.path());
        let events_path = path(dir, link, "events");
        let model_path = path(dir, link, "model.bin");

        // Try reusing an existing, validated `<link>.events` file.
        let reused = load_meta(dir, link).and_then(|meta| {
            if !events_path.exists() { return None }
            if items.len() < meta.items_len { return None }
            if items.len() == meta.items_len && items_bytes != meta.items_bytes { return None }
            if items.len() > meta.items_len && items_bytes < meta.items_bytes { return None }
            if ckpt::fingerprint(&items, meta.items_len) != meta.items_fp { return None }
            let events = Store::open(&events_path).ok()?;
            let events_bytes = file_len(events.path());
            if events.len() != meta.events_len
                || events_bytes != meta.events_bytes
                || ckpt::fingerprint(&events, meta.events_len) != meta.events_fp
            {
                return None;
            }
            Some((meta, events))
        });

        #[cfg(test)]
        let mut stats = LoadStats::default();

        if let Some((meta, events)) = reused {
            let mut epoch = meta.epoch;
            let mut head = meta.head;
            if items.len() > meta.items_len {
                for a in (meta.items_len..items.len()).step_by(4096) {
                    let lines = items.range(a, (a + 4096).min(items.len()))?;
                    #[cfg(test)]
                    { stats.items_scanned += lines.len(); }
                    let mut out: Vec<String> = vec![];
                    for l in lines {
                        let Ok(o) = serde_json::from_str::<Value>(&l) else { continue };
                        if o.get("c").is_some() {
                            if let Some(e) = rename(link, &o["c"]) { out.push(e.to_string()) }
                        } else {
                            if let Some(h) = o["head"].as_u64() { head = h }
                            if let Some(e) = o["epoch"].as_str() { epoch = e.to_string() }
                        }
                    }
                    if !out.is_empty() {
                        events.append_many(&out.iter().map(String::as_str).collect::<Vec<_>>())?;
                    }
                }
                save_meta(dir, link, &epoch, head, &items, &events);
            }

            let loaded_model = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                Model::load_from(&events, &model_path)
            })).unwrap_or(None);
            let loaded_ckpt = try_load_ckpt(dir, link, &events);

            let model_at = loaded_model.as_ref().map_or(0, |m| m.lines as usize);
            let ckpt_at = loaded_ckpt.as_ref().map_or(0, |c| c.events_len);
            let model_hit = loaded_model.is_some();
            let ckpt_hit = loaded_ckpt.is_some();

            let mut model = loaded_model.unwrap_or_default();
            let (mut bots, mut replay) = match loaded_ckpt {
                Some(c) => (c.bots, ReplayAcc::from_events(c.replay)),
                None => (crate::bots::world::World::default(), ReplayAcc::default()),
            };

            let start = model_at.min(ckpt_at);
            if start < events.len() {
                for a in (start..events.len()).step_by(4096) {
                    let lines = events.range(a, (a + 4096).min(events.len()))?;
                    #[cfg(test)]
                    { stats.events_scanned += lines.len(); }
                    for (i, l) in lines.iter().enumerate() {
                        let idx = a + i;
                        let seq = idx + 1;
                        if idx >= model_at {
                            events.fold(idx, l, |l| model.apply_line(seq as u32, l));
                        }
                        if idx >= ckpt_at {
                            bots.apply_numbered(seq, l);
                            replay.push_line(l);
                        }
                    }
                    if a + lines.len() > model_at {
                        model.settle(&events);
                    }
                }
            }

            if events.len() > 0 {
                if !model_hit || model_at < events.len() {
                    if model.save_to(&events, &model_path).unwrap_or(false) && !model_hit && events.len() > 20_000 {
                        if let Some(dm) = Model::load_from(&events, &model_path) {
                            model = dm;
                        }
                    }
                }
                if !ckpt_hit || ckpt_at < events.len() {
                    save_ckpt(dir, link, &events, &bots, &replay);
                }
            }

            return Ok(Mirror {
                w: Mutex::new(Writer { epoch, head, items }),
                cache_key_path: mirror_cache_key_path(events.path()),
                events,
                model: RwLock::new(model),
                bots: RwLock::new(bots),
                pages: Default::default(),
                replay: Mutex::new(Some(replay)),
                shown: AtomicU64::new(0),
                #[cfg(test)]
                load_stats: stats,
            });
        }

        // Cold rebuild: recreate `<link>.events` and fold model, bots, and replay in ONE pass (0 `events.range` scans).
        for e in ["events", "meta.json", "model.bin", "ckpt.json"] {
            let _ = std::fs::remove_file(path(dir, link, e));
        }
        #[cfg(test)]
        { stats.rebuilt_events = true; }
        let events = Store::open(&events_path)?;
        let (mut epoch, mut head) = (String::new(), 0u64);
        let mut model = Model::default();
        let mut bots = crate::bots::world::World::default();
        let mut replay = ReplayAcc::default();

        for a in (0..items.len()).step_by(4096) {
            let lines = items.range(a, (a + 4096).min(items.len()))?;
            #[cfg(test)]
            { stats.items_scanned += lines.len(); }
            let mut out: Vec<String> = vec![];
            for l in lines {
                let Ok(o) = serde_json::from_str::<Value>(&l) else { continue };
                if o.get("c").is_some() {
                    if let Some(e) = rename(link, &o["c"]) { out.push(e.to_string()) }
                } else {
                    if let Some(h) = o["head"].as_u64() { head = h }
                    if let Some(e) = o["epoch"].as_str() { epoch = e.to_string() }
                }
            }
            if !out.is_empty() {
                let first = events.append_many(&out.iter().map(String::as_str).collect::<Vec<_>>())?;
                for (i, l) in out.iter().enumerate() {
                    let idx = first + i;
                    let seq = idx + 1;
                    events.fold(idx, l, |l| model.apply_line(seq as u32, l));
                    bots.apply_numbered(seq, l);
                    replay.push_line(l);
                }
                model.settle(&events);
            }
        }

        save_meta(dir, link, &epoch, head, &items, &events);
        if events.len() > 0 {
            if model.save_to(&events, &model_path).unwrap_or(false) && events.len() > 20_000 {
                if let Some(dm) = Model::load_from(&events, &model_path) {
                    model = dm;
                }
            }
            save_ckpt(dir, link, &events, &bots, &replay);
        }

        Ok(Mirror {
            w: Mutex::new(Writer { epoch, head, items }),
            cache_key_path: mirror_cache_key_path(events.path()),
            events,
            model: RwLock::new(model),
            bots: RwLock::new(bots),
            pages: Default::default(),
            replay: Mutex::new(Some(replay)),
            shown: AtomicU64::new(0),
            #[cfg(test)]
            load_stats: stats,
        })
    }
}

impl FarStore {
    /// Every mirror under `<home>/far`, rebuilt (blocking: call it off the async workers).
    pub fn open(home: &Path) -> anyhow::Result<Arc<FarStore>> {
        let dir = home.join("far"); std::fs::create_dir_all(&dir)?;
        let mut m = HashMap::new();
        for e in std::fs::read_dir(&dir)?.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("jsonl") { continue }
            let Some(link) = p.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
            if safe(&link) { m.insert(link.clone(), Arc::new(Mirror::load(&dir, &link)?)); }
        }
        Ok(Arc::new(FarStore { dir, m: RwLock::new(m), stats: CacheCounters::default() }))
    }
    fn get(&self, link: &str) -> Option<Arc<Mirror>> { self.m.read().unwrap().get(link).cloned() }
    pub fn head(&self, link: &str) -> u64 { self.get(link).map_or(0, |m| m.w.lock().unwrap().head) }
    /// Whether more of this mirror is on the disk than the views were given: a start, before the mirrors are given, or a batch whose showing did not come to its end.
    pub fn behind(&self, link: &str) -> bool { self.get(link).is_some_and(|m| m.shown.load(Ordering::Relaxed) != m.w.lock().unwrap().head) }
    /// The views have all of this mirror up to `head`.
    pub fn set_shown(&self, link: &str, head: u64) { if let Some(m) = self.get(link) { m.shown.store(head, Ordering::Relaxed) } }
    pub fn epoch(&self, link: &str) -> String { self.get(link).map(|m| m.w.lock().unwrap().epoch.clone()).unwrap_or_default() }
    pub fn links(&self) -> Vec<String> { let mut v: Vec<String> = self.m.read().unwrap().keys().cloned().collect(); v.sort(); v }
    /// Fr.recv: a batch from `link` that follows `since` and ends at `to`. A different epoch starts the mirror over; a
    /// batch past a gap changes nothing; of an overlapping batch only the new items are taken, durably, in order.
    /// (Blocking: fsyncs, under this link's writer lock only.)
    pub fn take(&self, link: &str, epoch: &str, since: u64, to: u64, items: &[Item]) -> anyhow::Result<Taken> {
        anyhow::ensure!(safe(link), "not a link id");
        let mut reset = false;
        let mirror = {
            let cur = self.get(link);
            let changed = match &cur { Some(m) => epoch_changed(&m.w.lock().unwrap().epoch, epoch), None => false };
            if changed || cur.is_none() {
                // (a new mirror is made before the map is locked: its files are written without holding up other links)
                let fresh = Arc::new(Mirror::fresh(&self.dir, link, epoch)?);
                reset = changed;
                self.m.write().unwrap().insert(link.to_string(), fresh.clone());
                fresh
            } else { cur.unwrap() }
        };
        let mut w = mirror.w.lock().unwrap();
        let got = far::take(w.head, since, to, items);
        if got.gap { return Ok(Taken { got, events: vec![], reset, touched: vec![] }) }
        let mut lines: Vec<String> = got.items.iter().map(|i| i.json().to_string()).collect();
        lines.push(json!({"head": got.head}).to_string());
        let events: Vec<Value> = got.items.iter().filter_map(|i| rename(link, &i.c)).collect();
        let texts: Vec<String> = events.iter().map(Value::to_string).collect();
        let first = w.items.append_mirror_batch(
            &lines.iter().map(String::as_str).collect::<Vec<_>>(),
            &mirror.events,
            &texts.iter().map(String::as_str).collect::<Vec<_>>(),
        )?;
        let mut touched_set: HashSet<String> = HashSet::new();
        let mut touched: Vec<String> = Vec::new();
        if !events.is_empty() {
            let mut model = mirror.model.write().unwrap();
            for (i, t) in texts.iter().enumerate() { model.apply_line((first + i + 1) as u32, t) }
            model.settle(&mirror.events);
            drop(model);
            let mut bots = mirror.bots.write().unwrap();
            for (i, t) in texts.iter().enumerate() { bots.apply_numbered(first + i + 1, t) }
            drop(bots);
            if let Some(replay) = mirror.replay.lock().unwrap().as_mut() { for e in &events { replay.push_value(e.clone()) } }
            for e in &events {
                if let Some(th) = touched_thread(e) {
                    if touched_set.insert(th.to_string()) {
                        touched.push(th.to_string());
                    }
                }
            }
            if !touched.is_empty() {
                let mut pc = mirror.pages.lock().unwrap();
                let mut inv = 0u64;
                for th in &touched {
                    inv += pc.invalidate_thread(th) as u64;
                }
                if inv > 0 {
                    self.stats.invalidations.fetch_add(inv, Ordering::Relaxed);
                }
            }
        }
        w.head = got.head;
        save_meta(&self.dir, link, &w.epoch, w.head, &w.items, &mirror.events);
        Ok(Taken { got, events, reset, touched })
    }
    /// What the presenter needs to show a mirror after a restart: every event except the history of messages and
    /// activity, plus the last message of each thread (sidebar rows and previews), not the whole mirror.
    /// The first call after a start hands over what the load folded. Any later one (the presenter was rebuilt) reads it from
    /// the disk: the checkpoint's list and the events after it, or every event when there is no valid checkpoint (blocking).
    pub fn replay_events(&self, link: &str) -> Vec<Value> {
        let Some(m) = self.get(link) else { return vec![] };
        if let Some(r) = m.replay.lock().unwrap().take() { return r.into_events() }
        let (mut acc, at) = match try_load_ckpt(&self.dir, link, &m.events) {
            Some(c) => (ReplayAcc::from_events(c.replay), c.events_len),
            None => Default::default(),
        };
        let end = m.events.len();
        for a in (at..end).step_by(4096) {
            match m.events.range(a, (a + 4096).min(end)) {
                Ok(lines) => for l in &lines { acc.push_line(l) },
                Err(e) => eprintln!("far: could not read the mirror of {link} from line {a}: {e:#}"),
            }
        }
        acc.into_events()
    }
    /// Read-through cache statistics across all mirrored links.
    #[cfg(test)]
    pub fn cache_stats(&self) -> CacheStats { self.stats.snapshot() }
    /// Pre-warm a single mirrored thread's newest pages (`cap = 32` for open/switch and `cap = 8` for sidebar previews)
    /// into the in-memory read-through cache without holding the `Model` lock across disk I/O.
    pub fn prefetch_thread(&self, thread: &str) -> bool {
        let Some(m) = self.get(&far::link(thread)) else { return false };
        let mut warmed = false;
        for cap in [32usize, 8usize] {
            let (tip, snap) = {
                let model = m.model.read().unwrap();
                if !model.threads.contains_key(thread) { return false }
                let tip = model.tip(thread);
                if m.pages.lock().unwrap().has_fresh(thread, cap, tip) { continue }
                (tip, model.display_snap(thread, 0))
            };
            let (_, picks) = snap.pick(cap);
            if let Ok(page) = Model::hydrate_page(&m.events, picks) {
                m.pages.lock().unwrap().put(thread, cap, tip, page);
                warmed = true;
            }
        }
        if warmed { self.stats.prefetches.fetch_add(1, Ordering::Relaxed); }
        warmed
    }
    /// Return the top `max_threads` hottest (most recently active, non-deleted, non-archived) threads for `link`.
    pub fn hot_threads(&self, link: &str, max_threads: usize) -> Vec<String> {
        let Some(m) = self.get(link) else { return vec![] };
        let model = m.model.read().unwrap();
        let mut rows: Vec<(u64, String)> = model
            .threads
            .iter()
            .filter(|(_, t)| !t.deleted && !t.archived)
            .map(|(id, t)| (t.activity.max(t.created), id.clone()))
            .collect();
        rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        rows.truncate(max_threads);
        rows.into_iter().map(|(_, id)| id).collect()
    }
}

impl FarView for FarStore {
    fn has(&self, thread: &str) -> bool {
        let l = far::link(thread);
        !l.is_empty() && self.get(&l).map_or(false, |m| m.model.read().unwrap().threads.contains_key(thread))
    }
    fn page(&self, thread: &str, before: u64, limit: usize) -> Option<Page> {
        let m = self.get(&far::link(thread))?;
        if before == 0 {
            let cap = limit.clamp(1, 32);
            let (tip, snap) = {
                let model = m.model.read().unwrap();
                if !model.threads.contains_key(thread) { return None }
                let tip = model.tip(thread);
                if let Some(hit) = m.pages.lock().unwrap().get(thread, cap, tip) {
                    self.stats.hits.fetch_add(1, Ordering::Relaxed);
                    return Some(hit);
                }
                (tip, model.display_snap(thread, 0))
            };
            let (_, picks) = snap.pick(cap);
            let page = Model::hydrate_page(&m.events, picks).ok()?;
            m.pages.lock().unwrap().put(thread, cap, tip, page.clone());
            self.stats.misses.fetch_add(1, Ordering::Relaxed);
            return Some(page);
        }
        let snap = {
            let model = m.model.read().unwrap();
            if !model.threads.contains_key(thread) { return None }
            model.display_snap(thread, before)
        };
        let (_, picks) = snap.pick(limit);
        Model::hydrate_page(&m.events, picks).ok()
    }
    fn latest_context(&self, thread: &str) -> Vec<Row> {
        let Some(m) = self.get(&far::link(thread)) else { return vec![] };
        let snap = {
            let model = m.model.read().unwrap();
            model.context_snap(thread, 128)
        };
        let ents = snap.resolve().latest_context_ents(128);
        Model::hydrate_latest_context(&m.events, &ents).unwrap_or_default()
    }
    fn bots(&self, link: &str, f: &mut dyn FnMut(&crate::bots::world::World)) -> bool {
        let Some(m) = self.get(link) else { return false };
        f(&m.bots.read().unwrap()); true
    }
    fn event(&self, link: &str, n: usize) -> Option<String> { if n == 0 { return None } self.get(link)?.events.get(n - 1).ok() }
    fn drop_link(&self, link: &str) -> bool {
        if !safe(link) { return false }
        let had = self.m.write().unwrap().remove(link);
        // (a writer mid-`take` holds its own Arc; its file is unlinked under it and goes when it lets go)
        if let Some(m) = &had {
            let _w = m.w.lock().unwrap();
            let n = m.pages.lock().unwrap().clear() as u64;
            if n > 0 { self.stats.invalidations.fetch_add(n, Ordering::Relaxed); }
        }
        for e in LINK_EXTS { let _ = std::fs::remove_file(path(&self.dir, link, e)); }
        had.is_some()
    }
    fn window_stamp(&self, thread: &str) -> Option<(PathBuf, crate::model::ThreadPageStamp)> {
        let m = self.get(&far::link(thread))?;
        let model = m.model.read().unwrap();
        if !model.threads.contains_key(thread) { return None }
        Some((m.cache_key_path.clone(), model.thread_page_stamp(thread)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn home(tag: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("farstore-{tag}")) }
    fn it(n: u64, c: Value) -> Item { Item { n, c } }
    fn thread(n: u64, id: &str) -> Item { it(n, json!({"$":"ThreadCreated","id":id,"project":"","title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":n})) }
    fn msg(n: u64, th: &str, role: &str, text: &str) -> Item { it(n, json!({"$":"MessagePosted","thread":th,"msg":format!("m{n}"),"role":role,"text":text,"at":n})) }

    /// A full disk between the two appends must not put the retried message
    /// in the source log twice, even when the retry includes a newer message.
    #[cfg(unix)]
    #[test]
    fn retry88_mirror_recovers_when_the_second_append_fails() {
        use crate::store::short_write;
        if !short_write::child() { return }
        let mut counts = Vec::new();
        for extra in [false, true] {
            let h = home("full");
            let fs = FarStore::open(&h).unwrap();
            // The renamed events are larger, so only their append hits the limit.
            let link = &"L".repeat(78);
            let mut messages = vec![thread(1, "t")];
            for i in 2..=10 { messages.push(msg(i, "t", "user", "kept")); }
            fs.take(link, "e", 0, 10, &messages).unwrap();
            let items = path(&fs.dir, link, "jsonl");
            let events = path(&fs.dir, link, "events");
            let size = |p: &Path| std::fs::metadata(p).unwrap().len();
            let before = size(&events);
            let source = size(&items);
            let mut batch = vec![msg(11, "t", "user", "retry")];
            let cap = short_write::limit(before + 12);
            let r = fs.take(link, "e", 10, 11, &batch);
            drop(cap);
            assert!(r.is_err());
            assert_eq!((fs.head(link), size(&events), size(&items)), (10, before, source));
            if extra { batch.push(msg(12, "t", "assistant", "later")); }
            let end = if extra { 12 } else { 11 };
            let taken = fs.take(link, "e", 10, end, &batch).unwrap();
            assert_eq!(taken.events.len(), batch.len());
            let rows = |store: &FarStore| store.page(&format!("{link}~t"), 0, 32).unwrap().rows.len();
            let live = rows(&fs);
            let kept = std::fs::read_to_string(&items).unwrap().lines().filter(|l| l.contains("retry")).count();
            drop(fs);
            let warm = rows(&FarStore::open(&h).unwrap());
            std::fs::remove_file(&events).unwrap();
            let cold = rows(&FarStore::open(&h).unwrap());
            eprintln!("R88mirror end={end} copies={kept} live={live} warm={warm} cold={cold}");
            counts.push((kept, live, warm, cold));
        }
        assert_eq!(counts, [(1, 10, 10, 10), (1, 11, 11, 11)]);
    }

    #[test] fn far_a_batch_twice_late_or_past_a_gap_is_harmless() {
        let h = home("order"); let fs = FarStore::open(&h).unwrap();
        fs.take("L", "e", 0, 2, &[thread(1, "t"), msg(2, "t", "user", "a")]).unwrap();
        let again = fs.take("L", "e", 0, 2, &[thread(1, "t"), msg(2, "t", "user", "a")]).unwrap();
        assert!(again.events.is_empty() && fs.head("L") == 2, "the same batch again takes nothing");
        let gap = fs.take("L", "e", 5, 7, &[msg(6, "t", "user", "x")]).unwrap();
        assert!(gap.got.gap && gap.events.is_empty() && fs.head("L") == 2, "past a gap nothing is taken");
        let over = fs.take("L", "e", 1, 3, &[msg(2, "t", "user", "a"), msg(3, "t", "assistant", "b")]).unwrap();
        assert_eq!(over.events.len(), 1, "of an overlap only what is new"); assert_eq!(fs.head("L"), 3);
        assert_eq!(fs.page("L~t", 0, 32).unwrap().rows.len(), 2);
        let _ = std::fs::remove_dir_all(h);
    }
    #[test] fn far_a_mirror_survives_a_restart_in_the_format() {
        let h = home("restart");
        { let fs = FarStore::open(&h).unwrap(); fs.take("L", "e1", 0, 2, &[thread(1, "t"), msg(2, "t", "user", "kept")]).unwrap(); }
        let text = std::fs::read_to_string(h.join("far/L.jsonl")).unwrap(); let mut ls = text.lines();
        assert_eq!(ls.next().unwrap(), r#"{"epoch":"e1","tail":0}"#); assert!(ls.next().unwrap().starts_with(r#"{"n":1,"c":{"$":"ThreadCreated""#));
        assert_eq!(text.lines().last().unwrap(), r#"{"head":2}"#);
        let fs = FarStore::open(&h).unwrap();
        assert_eq!((fs.head("L"), fs.epoch("L")), (2, "e1".to_string())); assert_eq!(fs.page("L~t", 0, 32).unwrap().rows[0].text, "kept");
        let again = fs.take("L", "e1", 0, 2, &[thread(1, "t"), msg(2, "t", "user", "kept")]).unwrap(); assert!(again.events.is_empty());
        let _ = std::fs::remove_dir_all(h);
    }

    // Warm: the old sidecars still describe the committed prefix. Cold: even the
    // derived files and meta made from the uncommitted rows have reached disk.
    fn interrupted_batch(cut: &str, warm: bool) {
        let h = home("interrupted");
        let file = h.join("far/L.jsonl");
        let events = h.join("far/L.events");
        let batch = [msg(3, "t", "assistant", "middle"), msg(4, "t", "assistant", "last")];
        let fs = FarStore::open(&h).unwrap();
        fs.take("L", "e", 0, 2, &[thread(1, "t"), msg(2, "t", "user", "first")]).unwrap();
        drop(fs);
        let fs = FarStore::open(&h).unwrap(); // also make the prefix checkpoints
        let prefix = std::fs::read(&file).unwrap();
        let before = std::fs::read(&events).unwrap();
        let meta = std::fs::read(h.join("far/L.meta.json")).unwrap();
        fs.take("L", "e", 2, 4, &batch).unwrap();
        let full = std::fs::read(&file).unwrap();
        let expected = std::fs::read(&events).unwrap();
        drop(fs);
        let tail = &full[prefix.len()..];
        let mut lines = tail.split_inclusive(|&b| b == b'\n');
        let first = lines.next().unwrap().len();
        let head = first + lines.next().unwrap().len();
        assert_eq!(&tail[head..], b"{\"head\":4}\n");
        let at = match cut {
            "first" => 10,
            "last" => first + 10,
            "missing" => head,
            "torn" => head + 4,
            "newline" => tail.len() - 1,
            _ => unreachable!(),
        };
        if warm {
            std::fs::write(&events, &before).unwrap();
            std::fs::write(h.join("far/L.meta.json"), meta).unwrap();
        }
        std::fs::write(&file, &prefix).unwrap();
        // Interrupt the receiver twice in a row while refilling the same batch.
        for attempt in 0..2 {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(&tail[..at]).unwrap();
            let fs = FarStore::open(&h).unwrap();
            assert_eq!(fs.head("L"), 2);
            assert_eq!(fs.get("L").unwrap().load_stats.rebuilt_events, !warm && attempt == 0);
            assert_eq!(fs.page("L~t", 0, 32).unwrap().rows.len(), 1);
            assert_eq!(std::fs::read(&events).unwrap(), before);
            assert_eq!(std::fs::read(&file).unwrap(), prefix);
        }
        let fs = FarStore::open(&h).unwrap();
        fs.take("L", "e", fs.head("L"), 4, &batch).unwrap();
        drop(fs);
        let fs = FarStore::open(&h).unwrap();
        assert_eq!(fs.head("L"), 4);
        assert_eq!(fs.page("L~t", 0, 32).unwrap().rows.len(), 3);
        assert_eq!(std::fs::read(&events).unwrap(), expected);
        assert_eq!(std::fs::read(&file).unwrap(), full);
    }

    #[test] fn far_batch_missing_head_warm() { interrupted_batch("missing", true) }
    #[test] fn far_batch_missing_head_cold() { interrupted_batch("missing", false) }
    #[test] fn far_batch_torn_head_warm() { interrupted_batch("torn", true) }
    #[test] fn far_batch_torn_head_cold() { interrupted_batch("torn", false) }
    #[test] fn far_batch_cut_inside_first_item() { interrupted_batch("first", true) }
    #[test] fn far_batch_cut_inside_last_item() { interrupted_batch("last", false) }
    #[test] fn far_batch_head_needs_its_newline() { interrupted_batch("newline", true) }

    #[test]
    fn far_batch_keeps_legacy_headers_and_batches_without_epoch() {
        let h = home("legacy");
        let dir = h.join("far");
        std::fs::create_dir_all(&dir).unwrap();
        let header = "{\"epoch\":\"old\"}\n";
        let old = format!("{}\n{}\n{{\"head\":2}}\n", thread(1, "t").json(), msg(2, "t", "user", "kept").json());
        std::fs::write(dir.join("L.jsonl"), header).unwrap();
        std::fs::write(dir.join("M.jsonl"), &old).unwrap();
        let fs = FarStore::open(&h).unwrap();
        assert_eq!(fs.epoch("L"), "old");
        assert_eq!(fs.head("M"), 2);
        assert_eq!(fs.page("M~t", 0, 32).unwrap().rows[0].text, "kept");
        assert_eq!(std::fs::read_to_string(dir.join("L.jsonl")).unwrap(), header);
        assert_eq!(std::fs::read_to_string(dir.join("M.jsonl")).unwrap(), old);
    }

    #[test]
    fn far_batch_first_batch_and_split_boundary() {
        let h = home("split");
        let dir = h.join("far");
        std::fs::create_dir_all(&dir).unwrap();
        let header = "{\"epoch\":\"e\",\"tail\":0}\n";
        // Split the previous head across blocks. An older file without an epoch
        // can also stop during its very first batch, with no complete prefix.
        let prefix = format!("{header}{}\n{{\"head\":1}}\n", thread(1, "t").json());
        let mut tail = format!("{}\n", msg(2, "t", "assistant", &"x".repeat(5000)).json()).into_bytes();
        tail.resize(8192 - 5, b'x');
        for (link, keep) in [("L", header), ("M", prefix.as_str()), ("N", "")] {
            let p = path(&dir, link, "jsonl");
            std::fs::write(&p, [keep.as_bytes(), &tail].concat()).unwrap();
            let items = open_items(&p).unwrap();
            assert_eq!(items.len(), keep.lines().count());
            assert_eq!(std::fs::read(&p).unwrap(), keep.as_bytes());
        }
    }

    #[test]
    fn far_batch_intact_restart_keeps_all_files_untouched() {
        let h = home("intact");
        let threads: Vec<_> = (1..=50).map(|n| thread(n, &format!("t{n}"))).collect();
        FarStore::open(&h).unwrap().take("L", "e", 0, 50, &threads).unwrap();
        drop(FarStore::open(&h).unwrap()); // make all checkpoints
        let files = LINK_EXTS.map(|ext| path(&h.join("far"), "L", ext));
        let saved = files.each_ref().map(|p| {
            let file = std::fs::OpenOptions::new().write(true).open(p).unwrap();
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000)).unwrap();
            (std::fs::read(p).unwrap(), file.metadata().unwrap().modified().unwrap())
        });
        let log = &saved[0].0;
        let mut reads = Vec::new();
        let end = committed_end(log.len() as u64, |buf, off| {
            reads.push((off, buf.len()));
            buf.copy_from_slice(&log[off as usize..][..buf.len()]);
            Ok(())
        }).unwrap();
        assert_eq!(end, log.len() as u64);
        assert_eq!(reads, [(end - 4096, 4096)]);
        let fs = FarStore::open(&h).unwrap();
        assert_eq!(fs.head("L"), 50);
        let m = fs.get("L").unwrap();
        assert!(!m.load_stats.rebuilt_events);
        assert_eq!((m.load_stats.items_scanned, m.load_stats.events_scanned), (0, 0));
        for (p, (bytes, time)) in files.iter().zip(saved) {
            assert_eq!(std::fs::metadata(p).unwrap().modified().unwrap(), time, "{}", p.display());
            assert_eq!(std::fs::read(p).unwrap(), bytes);
        }
    }

    #[test] fn far_another_epoch_starts_the_mirror_over() {
        let h = home("epoch"); let fs = FarStore::open(&h).unwrap();
        fs.take("L", "old", 0, 2, &[thread(1, "t"), msg(2, "t", "user", "old")]).unwrap();
        let t = fs.take("L", "new", 0, 1, &[thread(1, "u")]).unwrap();
        assert!(t.reset && fs.head("L") == 1 && fs.epoch("L") == "new");
        assert!(!fs.has("L~t") && fs.has("L~u"), "what the old history held is gone");
        let t = fs.take("L", "", 1, 1, &[]).unwrap(); assert!(!t.reset, "a batch with no epoch (legacy) keeps the mirror");
        assert_eq!(fs.take("L", "new", 1, 1, &[]).unwrap().reset, false);
        let _ = std::fs::remove_dir_all(h);
    }
    #[test] fn far_what_stays_home_never_reaches_a_mirror() {
        let h = home("home"); let fs = FarStore::open(&h).unwrap();
        let t = fs.take("L", "e", 0, 2, &[it(1, json!({"$":"SettingSet","key":"k","value":"v","at":1})), thread(2, "t")]).unwrap();
        assert_eq!(t.events.len(), 1, "a setting is not a mirrored change"); assert_eq!(t.got.head, 2);
        assert!(fs.take("../x", "e", 0, 0, &[]).is_err() && fs.take("", "e", 0, 0, &[]).is_err(), "a link id is a plain word");
        let _ = std::fs::remove_dir_all(h);
    }

    #[test]
    fn far_corrupt_or_truncated_sidecars_and_drop_link_recover_cleanly() {
        let h = home("corrupt");
        {
            let fs = FarStore::open(&h).unwrap();
            fs.take("L", "e1", 0, 3, &[thread(1, "t1"), msg(2, "t1", "user", "u1"), msg(3, "t1", "assistant", "a1")]).unwrap();
        }
        let baseline = {
            let fs = FarStore::open(&h).unwrap();
            (fs.get("L").unwrap().model.read().unwrap().digest(), fs.replay_events("L"))
        };

        // 1. Corrupt ckpt.json -> still reuses .events and model.bin, recovers cleanly.
        std::fs::write(h.join("far/L.ckpt.json"), b"{corrupt").unwrap();
        {
            let fs = FarStore::open(&h).unwrap();
            assert!(!fs.get("L").unwrap().load_stats.rebuilt_events);
            assert_eq!(fs.replay_events("L"), baseline.1);
            assert_eq!(fs.get("L").unwrap().model.read().unwrap().digest(), baseline.0);
        }

        // 2. Corrupt model.bin -> recovers cleanly.
        std::fs::write(h.join("far/L.model.bin"), b"not-a-model").unwrap();
        {
            let fs = FarStore::open(&h).unwrap();
            assert!(!fs.get("L").unwrap().load_stats.rebuilt_events);
            assert_eq!(fs.get("L").unwrap().model.read().unwrap().digest(), baseline.0);
        }

        // 3. Truncated/corrupt .events -> falls back to full rebuild from .jsonl.
        std::fs::write(h.join("far/L.events"), b"corrupt\n").unwrap();
        {
            let fs = FarStore::open(&h).unwrap();
            assert!(fs.get("L").unwrap().load_stats.rebuilt_events);
            assert_eq!(fs.get("L").unwrap().model.read().unwrap().digest(), baseline.0);
            assert_eq!(fs.replay_events("L"), baseline.1);
        }

        // 4. Epoch change wipes old sidecars and drop_link removes all 5 files.
        {
            let fs = FarStore::open(&h).unwrap();
            let t = fs.take("L", "e2", 0, 1, &[thread(1, "t2")]).unwrap();
            assert!(t.reset);
            assert!(fs.has("L~t2") && !fs.has("L~t1"));
            assert!(fs.drop_link("L"));
        }
        for e in LINK_EXTS {
            assert!(!h.join(format!("far/L.{e}")).exists(), "drop_link must remove L.{e}");
        }
        let _ = std::fs::remove_dir_all(h);
    }

    /// Events the mirror of `link` holds in memory for `replay_events`.
    fn held(fs: &FarStore, link: &str) -> usize { fs.get(link).unwrap().replay.lock().unwrap().as_ref().map_or(0, |r| r.all.len()) }
    fn turn(n: u64, th: &str) -> Item { it(n, json!({"$":"TurnChanged","thread":th,"turn":format!("k{n}"),"state":"running","at":n})) }

    /// A mirror's history is not kept in memory: a start hands over what it read once, and later replays read the disk.
    #[test]
    fn far_a_mirror_holds_no_events_once_they_were_replayed() {
        let h = home("held");
        let mut items = vec![thread(1, "t")];
        items.extend((2..=1000).map(|n| if n % 10 == 0 { msg(n, "t", "user", "text") } else { turn(n, "t") }));
        let live = {
            let fs = FarStore::open(&h).unwrap();
            fs.take("L", "e", 0, 1000, &items).unwrap();
            assert_eq!(held(&fs, "L"), 0, "a mirror taken live");
            fs.replay_events("L")
        };
        assert_eq!(live.len(), 1 + 899 + 1);
        let fs = FarStore::open(&h).unwrap();
        assert_eq!(fs.replay_events("L"), live);
        assert_eq!(held(&fs, "L"), 0, "after the replay of a start");
        fs.take("L", "e", 1000, 1001, &[turn(1001, "t")]).unwrap();
        assert_eq!(held(&fs, "L"), 0, "after another batch");
        assert_eq!(fs.replay_events("L").len(), live.len() + 1);
        assert_eq!(held(&fs, "L"), 0, "after the replay of a presenter rebuild");
    }

    /// Two mirrors taken in random batches (repeats, overlaps, gaps, new epochs), with restarts, cut last lines and lost or broken checkpoints
    /// in between: every replay is, byte for byte, what a list given each event as it came holds.
    #[test]
    fn far_a_replay_from_disk_is_the_list_kept_in_memory() {
        // (side by side: nearly all of it waits for the disk)
        std::thread::scope(|sc| for seed in 1..=8u64 { sc.spawn(move || {
            let mut x = seed.wrapping_mul(0x9e3779b97f4a7c15);
            let mut rnd = |n: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x % n };
            let h = home("same");
            let mut fs = FarStore::open(&h).unwrap();
            let links = ["L", "M"];
            let mut kept: [ReplayAcc; 2] = Default::default();
            let mut epoch = [0u64; 2];
            for _ in 0..60 {
                let k = rnd(2) as usize;
                let l = links[k];
                match rnd(12) {
                    0 => { drop(fs); fs = FarStore::open(&h).unwrap() }
                    1 => {
                        drop(fs);
                        let f = h.join(format!("far/{l}.{}", ["events", "jsonl", "ckpt.json"][rnd(3) as usize]));
                        if f.exists() {
                            use std::io::Write;
                            std::fs::OpenOptions::new().append(true).open(&f).unwrap().write_all(br#"{"n":7,"c":{"$":"Turn"#).unwrap();
                        }
                        fs = FarStore::open(&h).unwrap();
                    }
                    2 => { let _ = std::fs::remove_file(h.join(format!("far/{l}.ckpt.json"))); }
                    r => {
                        if r == 3 { epoch[k] += 1 }
                        let e = format!("e{}", epoch[k]);
                        let head = if epoch_changed(&fs.epoch(l), &e) { 0 } else { fs.head(l) };
                        let since = match rnd(6) { 0 => head + 2, 1 | 2 => head.saturating_sub(rnd(5)), _ => head };
                        let to = since + rnd(40);
                        let items: Vec<Item> = (since + 1..=to).map(|n| {
                            let th = format!("t{}", rnd(5));
                            match rnd(9) {
                                0 => thread(n, &th),
                                1 | 2 => msg(n, &th, "user", &format!("é \"$\":\"WorkSet\" {}", rnd(9))),
                                3 => it(n, json!({"$":"ActivityLogged","thread":th,"id":format!("a{n}"),"kind":"tool","text":"x","at":n})),
                                4 => it(n, json!({"$":"SettingSet","key":"k","value":"v","at":n})),
                                _ => turn(n, &th),
                            }
                        }).collect();
                        let t = fs.take(l, &e, since, to, &items).unwrap();
                        if t.reset { kept[k] = ReplayAcc::default() }
                        for e in t.events { kept[k].push_value(e) }
                    }
                }
                for (k, l) in links.iter().enumerate() {
                    if rnd(3) > 0 { continue }
                    let a: Vec<String> = fs.replay_events(l).iter().map(Value::to_string).collect();
                    let b: Vec<String> = kept[k].events().iter().map(|e| e.to_string()).collect();
                    assert_eq!(a, b, "seed {seed}, {l}");
                }
            }
        }); });
    }
}
