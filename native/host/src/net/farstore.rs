//! The mirrors of the owner's other machines, one per link, kept outside `events.jsonl` and `Model` (hub reads
//! and writes that log: a mirror there would fold as local ids). Two files per link under `<home>/far/`:
//!
//! * `<link>.jsonl` — hub's own mirror format, so either hub reads it: a header `{"epoch":..,"tail":0}`, then
//!   each batch taken as its items `{"n":..,"c":..}` (the change as its owner numbers it, ids its own) and a
//!   `{"head":n}` line.
//! * `<link>.events` — derived and rebuilt at start from the items: each change renamed into this hub's ids
//!   (`far::change`, with `Origin.show`), one `Store` and one `Model` per link, so a page of a mirrored thread is
//!   `Model::page` over the mirror's own store. Nothing here grows the hub's log or index.
//!
//! `FarStore` is the hub's `api::FarView`: sidebar rows come from `fold_mirror` (the presenter), pages from here.
use super::{far::{self, Got, Item}, origin};
use crate::{api::FarView, model::{Model, Page, Row}, store::Store};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, RwLock,
    },
};

/// Maximum cached `(thread, cap)` newest-page entries per linked machine.
const HOT_CACHE_CAP: usize = 256;
type Tip = (usize, u32, usize, u32);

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

/// One mirror. The writer (epoch, head, the items file) is behind its own lock, held through the fsyncs of `take` and
/// nothing else; the derived events store is read without any lock (`Store` readers never wait for a writer); the
/// `Model` has a read-write lock held only to apply or to read an index. So a view of a mirrored thread never waits for a
/// disk write, and one link never waits for another.
struct Mirror {
    w: Mutex<Writer>,
    events: Store,
    model: RwLock<Model>,
    bots: RwLock<crate::bots::world::World>,
    pages: Mutex<HotPageCache>,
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

impl Mirror {
    fn fresh(dir: &Path, link: &str, epoch: &str) -> anyhow::Result<Mirror> {
        for e in ["jsonl", "events"] { let _ = std::fs::remove_file(path(dir, link, e)); }
        let items = Store::open(&path(dir, link, "jsonl"))?;
        items.append(&json!({"epoch": epoch, "tail": 0}).to_string())?;
        Ok(Mirror {
            w: Mutex::new(Writer { epoch: epoch.into(), head: 0, items }),
            events: Store::open(&path(dir, link, "events"))?,
            model: RwLock::new(Model::default()),
            bots: Default::default(),
            pages: Default::default(),
        })
    }
    /// Read a mirror back: the items file, then the derived events rebuilt from it.
    fn load(dir: &Path, link: &str) -> anyhow::Result<Mirror> {
        let items = Store::open(&path(dir, link, "jsonl"))?;
        let _ = std::fs::remove_file(path(dir, link, "events"));
        let events = Store::open(&path(dir, link, "events"))?;
        let (mut epoch, mut head) = (String::new(), 0u64);
        for a in (0..items.len()).step_by(4096) {
            let mut out: Vec<String> = vec![];
            for l in items.range(a, a + 4096)? {
                let Ok(o) = serde_json::from_str::<Value>(&l) else { continue };
                if o.get("c").is_some() { if let Some(e) = rename(link, &o["c"]) { out.push(e.to_string()) } }
                else { if let Some(h) = o["head"].as_u64() { head = h } if let Some(e) = o["epoch"].as_str() { epoch = e.to_string() } }
            }
            if !out.is_empty() { events.append_many(&out.iter().map(String::as_str).collect::<Vec<_>>())?; }
        }
        let model = Model::build(&events)?;
        let mut bots = crate::bots::world::World::default();
        for a in (0..events.len()).step_by(4096) { for (i, l) in events.range(a, a + 4096)?.iter().enumerate() { bots.apply_numbered(a + i + 1, l) } }
        Ok(Mirror {
            w: Mutex::new(Writer { epoch, head, items }),
            events,
            model: RwLock::new(model),
            bots: RwLock::new(bots),
            pages: Default::default(),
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
        w.items.append_many(&lines.iter().map(String::as_str).collect::<Vec<_>>())?;
        let events: Vec<Value> = got.items.iter().filter_map(|i| rename(link, &i.c)).collect();
        let mut touched_set: HashSet<String> = HashSet::new();
        let mut touched: Vec<String> = Vec::new();
        if !events.is_empty() {
            let texts: Vec<String> = events.iter().map(Value::to_string).collect();
            let first = mirror.events.append_many(&texts.iter().map(String::as_str).collect::<Vec<_>>())?;
            let mut model = mirror.model.write().unwrap();
            for (i, t) in texts.iter().enumerate() { model.apply_line((first + i + 1) as u32, t) }
            drop(model);
            let mut bots = mirror.bots.write().unwrap();
            for (i, t) in texts.iter().enumerate() { bots.apply_numbered(first + i + 1, t) }
            drop(bots);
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
        Ok(Taken { got, events, reset, touched })
    }
    /// What the presenter needs to show a mirror after a restart: every event except the history of messages and
    /// activity, plus the last message of each thread (sidebar rows and previews), not the whole mirror. Reads the
    /// derived store in chunks without any lock and keeps one message per thread while it scans (blocking).
    pub fn replay_events(&self, link: &str) -> Vec<Value> {
        let Some(m) = self.get(link) else { return vec![] };
        let events = m.events.clone();
        let mut last: HashMap<String, usize> = HashMap::new();
        let mut all: Vec<Option<Value>> = vec![];
        for a in (0..events.len()).step_by(4096) {
            for l in events.range(a, a + 4096).unwrap_or_default() {
                // (a message's text is parsed only to keep it if it is its thread's newest so far)
                let kind = if l.contains("\"$\":\"MessagePosted\"") { 1 } else if ["MessageFrom", "ActivityLogged", "TodosChanged", "TodosSet", "WorkSet"].iter().any(|k| l.contains(&format!("\"$\":\"{k}\""))) { 2 } else { 0 };
                if kind == 2 { continue }
                let Ok(e) = serde_json::from_str::<Value>(&l) else { continue };
                if kind == 1 {
                    let th = e["thread"].as_str().unwrap_or("").to_string();
                    if let Some(&old) = last.get(&th) { all[old] = None } // the previous one is dropped as soon as a newer one is seen
                    last.insert(th, all.len());
                }
                all.push(Some(e));
            }
        }
        all.into_iter().flatten().collect()
    }
    /// Read-through cache statistics across all mirrored links.
    pub fn cache_stats(&self) -> CacheStats { self.stats.snapshot() }
    /// Instantly invalidate cached pages for one mirrored thread (`<link>~<id>`).
    pub fn invalidate_thread(&self, thread: &str) {
        let Some(m) = self.get(&far::link(thread)) else { return };
        let n = m.pages.lock().unwrap().invalidate_thread(thread) as u64;
        if n > 0 { self.stats.invalidations.fetch_add(n, Ordering::Relaxed); }
    }
    /// Instantly invalidate all cached pages for one linked machine.
    pub fn invalidate_link(&self, link: &str) {
        let Some(m) = self.get(link) else { return };
        let n = m.pages.lock().unwrap().clear() as u64;
        if n > 0 { self.stats.invalidations.fetch_add(n, Ordering::Relaxed); }
    }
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
                (tip, model.thread_ents_snap(thread, 0))
            };
            let picks = snap.resolve().page_picks(0, cap);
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
    /// Pre-warm the hottest `max_threads` threads for `link` into the read-through page cache.
    pub fn prefetch_hot(&self, link: &str, max_threads: usize) -> usize {
        let mut n = 0;
        for th in self.hot_threads(link, max_threads) {
            if self.prefetch_thread(&th) { n += 1; }
        }
        n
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
                (tip, model.thread_ents_snap(thread, 0))
            };
            let picks = snap.resolve().page_picks(0, cap);
            let page = Model::hydrate_page(&m.events, picks).ok()?;
            m.pages.lock().unwrap().put(thread, cap, tip, page.clone());
            self.stats.misses.fetch_add(1, Ordering::Relaxed);
            return Some(page);
        }
        let snap = {
            let model = m.model.read().unwrap();
            if !model.threads.contains_key(thread) { return None }
            model.thread_ents_snap(thread, before)
        };
        let picks = snap.resolve().page_picks(before, limit);
        Model::hydrate_page(&m.events, picks).ok()
    }
    fn latest_context(&self, thread: &str) -> Vec<Row> {
        let Some(m) = self.get(&far::link(thread)) else { return vec![] };
        let snap = {
            let model = m.model.read().unwrap();
            model.thread_ents_snap(thread, 0)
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
        for e in ["jsonl", "events"] { let _ = std::fs::remove_file(path(&self.dir, link, e)); }
        had.is_some()
    }
    fn prefetch(&self, thread: &str) { let _ = self.prefetch_thread(thread); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn home(tag: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("farstore-{tag}")) }
    fn it(n: u64, c: Value) -> Item { Item { n, c } }
    fn thread(n: u64, id: &str) -> Item { it(n, json!({"$":"ThreadCreated","id":id,"project":"","title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":n})) }
    fn msg(n: u64, th: &str, role: &str, text: &str) -> Item { it(n, json!({"$":"MessagePosted","thread":th,"msg":format!("m{n}"),"role":role,"text":text,"at":n})) }

    #[test] fn far_take_keeps_a_mirror_outside_the_hub_and_pages_it() {
        let h = home("take"); let fs = FarStore::open(&h).unwrap();
        let t = fs.take("L1", "e1", 0, 3, &[thread(1, "t9"), msg(2, "t9", "user", "hello"), msg(3, "t9", "assistant", "hi back")]).unwrap();
        assert!(!t.got.gap && t.got.head == 3 && t.events.len() == 3);
        assert_eq!(t.events[0]["id"], "L1~t9", "renamed into this hub's ids");
        assert!(fs.has("L1~t9") && !fs.has("t9") && !fs.has("L2~t9") && !fs.has("nope"));
        let p = fs.page("L1~t9", 0, 32).unwrap();
        assert_eq!(p.rows.len(), 2); assert_eq!(p.rows[0].text, "hi back"); assert_eq!(p.rows[0].thread, "L1~t9");
        assert!(fs.page("L1~zz", 0, 32).is_none());
        let ctx = fs.latest_context("L1~t9"); assert_eq!(ctx.len(), 2);
        assert!(!h.join("events.jsonl").exists(), "nothing touches the hub's log");
        let _ = std::fs::remove_dir_all(h);
    }
    #[test] fn far_a_dropped_link_loses_its_mirror_on_disk_and_after_a_restart() {
        let h = home("drop");
        { let fs = FarStore::open(&h).unwrap(); fs.take("L", "e", 0, 1, &[thread(1, "t")]).unwrap(); fs.take("M", "e", 0, 1, &[thread(1, "u")]).unwrap();
          assert!(fs.drop_link("L")); assert!(!fs.drop_link("L"), "once"); assert!(!fs.drop_link("../x"));
          assert_eq!(fs.links(), ["M"]); assert!(!fs.has("L~t") && fs.has("M~u")); }
        assert!(!h.join("far/L.jsonl").exists() && !h.join("far/L.events").exists());
        assert_eq!(FarStore::open(&h).unwrap().links(), ["M"], "it does not come back");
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
    #[test] fn far_the_first_epoch_replaces_a_legacy_projection_and_survives_a_restart() {
        let h = home("late");
        { let fs = FarStore::open(&h).unwrap();
          fs.take("L", "", 0, 1, &[thread(1, "t")]).unwrap();           // a legacy push: no epoch yet
          let t = fs.take("L", "learned", 0, 2, &[thread(1, "u"), msg(2, "u", "user", "x")]).unwrap();
          assert!(t.reset, ": the first epoch-aware pull replaces the legacy projection (Fr.epoch.changed \"\" -> e)"); }
        let fs = FarStore::open(&h).unwrap();
        assert_eq!((fs.epoch("L"), fs.head("L")), ("learned".to_string(), 2), "the epoch is in the file's header: a restart keeps it");
        assert!(fs.has("L~u") && !fs.has("L~t"));
        let _ = std::fs::remove_dir_all(h);
    }
    #[test] fn far_a_slow_writer_does_not_hold_up_a_view_or_another_link() {
        let h = home("lock"); let fs = FarStore::open(&h).unwrap();
        fs.take("A", "e", 0, 2, &[thread(1, "t"), msg(2, "t", "user", "one")]).unwrap(); fs.take("B", "e", 0, 1, &[thread(1, "u")]).unwrap();
        // hold A's writer lock as a take in its fsync does: reads of A and takes on B go on
        let a = fs.get("A").unwrap(); let _w = a.w.lock().unwrap();
        use crate::api::FarView;
        assert!(fs.has("A~t") && fs.page("A~t", 0, 32).is_some() && !fs.latest_context("A~t").is_empty(), "views of A do not wait for A's writer");
        fs.take("B", "e", 1, 2, &[msg(2, "u", "user", "two")]).unwrap();
        assert_eq!(fs.page("B~u", 0, 32).unwrap().rows.len(), 1, "another link takes meanwhile");
        let _ = std::fs::remove_dir_all(h);
    }
    #[test] fn far_a_mirror_folds_its_bots_and_finds_a_rooms_posts_across_a_restart() {
        let h = home("bots");
        let items = [it(1, json!({"$":"BotSet","id":"b1","name":"Bub","thread":"t1","look":1,"persona":"","at":1})), it(2, json!({"$":"UberSet","bot":"b1","uid":"u","at":2})),
            it(3, json!({"$":"RoomSet","id":"r1","name":"Ring","members":"b1","at":3})), it(4, json!({"$":"RoomPosted","id":"p1","room":"r1","from":"Bub","text":"ding","hop":0,"at":4}))];
        let check = |fs: &FarStore| {
            let mut got = None;
            assert!(fs.bots("L", &mut |w| got = Some((w.bot("L~b1").map(|b| b.thread.clone()), w.setting("uber.bot", ""), w.room_lines.get("L~r1").cloned()))));
            let (th, uber, lines) = got.unwrap();
            assert_eq!((th.as_deref(), uber.as_str()), (Some("L~t1"), "L~b1"));
            let n = lines.unwrap()[0];
            let e: Value = serde_json::from_str(&fs.event("L", n).unwrap()).unwrap();
            assert_eq!((e["text"].as_str(), e["room"].as_str()), (Some("ding"), Some("L~r1")));
            assert!(!fs.bots("M", &mut |_| {}) && fs.event("L", 0).is_none());
        };
        { let fs = FarStore::open(&h).unwrap(); fs.take("L", "e", 0, 4, &items).unwrap(); check(&fs); }
        check(&FarStore::open(&h).unwrap());
        let _ = std::fs::remove_dir_all(h);
    }
    #[test] fn far_what_stays_home_never_reaches_a_mirror() {
        let h = home("home"); let fs = FarStore::open(&h).unwrap();
        let t = fs.take("L", "e", 0, 2, &[it(1, json!({"$":"SettingSet","key":"k","value":"v","at":1})), thread(2, "t")]).unwrap();
        assert_eq!(t.events.len(), 1, "a setting is not a mirrored change"); assert_eq!(t.got.head, 2);
        assert!(fs.take("../x", "e", 0, 0, &[]).is_err() && fs.take("", "e", 0, 0, &[]).is_err(), "a link id is a plain word");
        let _ = std::fs::remove_dir_all(h);
    }
    #[test] fn far_replay_keeps_state_and_the_last_message_not_the_history() {
        let h = home("replay"); let fs = FarStore::open(&h).unwrap();
        let mut xs = vec![thread(1, "t")];
        for i in 2..60 { xs.push(msg(i, "t", if i % 2 == 0 { "user" } else { "assistant" }, &format!("m{i}"))) }
        xs.push(it(60, json!({"$":"TurnChanged","thread":"t","state":"running","at":60})));
        fs.take("L", "e", 0, 60, &xs).unwrap();
        let r = fs.replay_events("L");
        assert_eq!(r.len(), 3, "the thread, its last message, its turn: {r:?}");
        assert_eq!(r.iter().filter(|e| e["$"] == "MessagePosted").count(), 1); assert_eq!(r[1]["text"], "m59");
        let _ = std::fs::remove_dir_all(h);
    }
    #[test] fn far_read_through_cache_prefetch_and_instant_push_invalidation() {
        let h = home("cache"); let fs = FarStore::open(&h).unwrap();
        fs.take("L", "e1", 0, 4, &[
            thread(1, "ta"), msg(2, "ta", "user", "a1"),
            thread(3, "tb"), msg(4, "tb", "user", "b1"),
        ]).unwrap();

        // Prefetch hot threads: both ta and tb are warmed before any read
        assert_eq!(fs.prefetch_hot("L", 4), 2);
        let s0 = fs.cache_stats();
        assert_eq!((s0.prefetches, s0.hits, s0.misses), (2, 0, 0));

        // First read of ta and tb are instant cache hits (0 misses)
        let pa = fs.page("L~ta", 0, 32).unwrap();
        let pb = fs.page("L~tb", 0, 32).unwrap();
        let pa8 = fs.page("L~ta", 0, 8).unwrap();
        assert_eq!(pa.rows[0].text, "a1");
        assert_eq!(pb.rows[0].text, "b1");
        assert_eq!(pa8.rows[0].text, "a1");
        let s1 = fs.cache_stats();
        assert_eq!((s1.hits, s1.misses), (3, 0), "all prefetched reads hit RAM");

        // Push a new message to ta: ta is instantly invalidated, tb stays cached!
        let taken = fs.take("L", "e1", 4, 5, &[msg(5, "ta", "assistant", "a2-fresh")]).unwrap();
        assert_eq!(taken.touched, vec!["L~ta".to_string()]);
        let s2 = fs.cache_stats();
        assert!(s2.invalidations >= 2, "both cap=32 and cap=8 for L~ta invalidated");

        // tb is still a cache hit; ta misses once and returns the fresh message
        let pb2 = fs.page("L~tb", 0, 32).unwrap();
        assert_eq!(pb2.rows[0].text, "b1");
        let pa2 = fs.page("L~ta", 0, 32).unwrap();
        assert_eq!(pa2.rows[0].text, "a2-fresh");
        let s3 = fs.cache_stats();
        assert_eq!(s3.hits, s1.hits + 1, "untouched thread stayed warm");
        assert_eq!(s3.misses, 1, "touched thread re-hydrated once");

        // Second read of ta is a warm cache hit again
        let pa3 = fs.page("L~ta", 0, 32).unwrap();
        assert_eq!(pa3.rows[0].text, "a2-fresh");
        assert_eq!(fs.cache_stats().hits, s3.hits + 1);
        let _ = std::fs::remove_dir_all(h);
    }
    /// Start time and memory of a big mirror (ignored: run by test/net/boat-scale-job.sh; prints one number each).
    #[test] #[ignore] fn scale_a_million_line_mirror() {
        use std::io::Write;
        fn rss_kb() -> u64 { std::fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()).unwrap_or(0) }
        let h = home("scale"); std::fs::create_dir_all(h.join("far")).unwrap();
        let n: u64 = std::env::var("SCALE_LINES").ok().and_then(|v| v.parse().ok()).unwrap_or(1_000_000);
        { let mut f = std::io::BufWriter::new(std::fs::File::create(h.join("far/L.jsonl")).unwrap());
          writeln!(f, r#"{{"epoch":"e","tail":0}}"#).unwrap();
          for t in 0..1000u64 { writeln!(f, "{}", thread(t + 1, &format!("t{t}")).json()).unwrap() }
          for i in 1001..=n { writeln!(f, "{}", msg(i, &format!("t{}", i % 1000), if i % 2 == 0 { "user" } else { "assistant" }, "a message of about a hundred bytes, the kind a thread holds many thousands of, for a size check").json()).unwrap() }
          writeln!(f, r#"{{"head":{n}}}"#).unwrap(); }
        let before = rss_kb(); let t0 = std::time::Instant::now();
        let fs = FarStore::open(&h).unwrap();
        let open = t0.elapsed(); let after = rss_kb();
        let t1 = std::time::Instant::now(); let p = { use crate::api::FarView; fs.page("L~t7", 0, 32).unwrap() }; let page = t1.elapsed();
        let t2 = std::time::Instant::now(); let r = fs.replay_events("L"); let replay = t2.elapsed();
        println!("SCALE lines={n} open={:.2}s rss_before={}MB rss_after={}MB (+{}MB) page(32)={:.2}ms rows={} replay={:.2}s replay_events={}", open.as_secs_f64(), before / 1024, after / 1024, (after - before) / 1024, page.as_secs_f64() * 1000.0, p.rows.len(), replay.as_secs_f64(), r.len());
        let _ = std::fs::remove_dir_all(h);
    }
}
