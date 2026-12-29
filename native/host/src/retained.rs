//! Two generations of reloadable values. A hit promotes the value with its
//! original admission charge. Each generation has a count and a byte limit.
use std::{collections::HashMap, hash::Hash};

pub struct Cache<K, V, const MAX: usize, const BYTES: usize> {
    new: HashMap<K, (V, usize)>,
    old: HashMap<K, (V, usize)>,
    bytes: usize,
}

impl<K, V, const MAX: usize, const BYTES: usize> Default for Cache<K, V, MAX, BYTES> {
    fn default() -> Self {
        Self {
            new: HashMap::new(),
            old: HashMap::new(),
            bytes: 0,
        }
    }
}

impl<K: Eq + Hash, V: Clone, const MAX: usize, const BYTES: usize> Cache<K, V, MAX, BYTES> {
    pub fn get(&mut self, key: K) -> Option<V> {
        self.get_if(key, |_| true)
    }

    /// Validate the borrowed value before cloning it or rotating generations.
    pub fn get_if(&mut self, key: K, valid: impl FnOnce(&V) -> bool) -> Option<V> {
        let (v, _) = self.new.get(&key).or_else(|| self.old.get(&key))?;
        if !valid(v) {
            self.evict(&key);
            return None;
        }
        if let Some((v, _)) = self.new.get(&key) {
            return Some(v.clone());
        }
        let (v, cost) = self.old.remove(&key)?;
        let result = v.clone();
        self.insert(key, v, cost);
        Some(result)
    }

    fn insert(&mut self, key: K, v: V, cost: usize) {
        if self.new.len() >= MAX || self.bytes + cost > BYTES {
            self.old = std::mem::take(&mut self.new);
            self.bytes = 0;
        }
        self.new.insert(key, (v, cost));
        self.bytes += cost;
    }

    pub fn put(&mut self, key: K, v: V, cost: usize) {
        // An oversize replacement must invalidate the old value as well.
        self.evict(&key);
        if cost <= BYTES {
            self.insert(key, v, cost);
        }
    }

    pub fn evict(&mut self, key: &K) {
        if let Some((_, cost)) = self.new.remove(key) {
            self.bytes -= cost;
        } else {
            self.old.remove(key);
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.new.len() + self.old.len()
    }
}

#[test]
fn promotions_replacements_and_evictions_respect_both_budgets() {
    let mut cache = Cache::<_, _, 5, 17>::default();
    for i in 1..1000 {
        cache.put(i % 11, i, i % 23);
        cache.get((i + 2) % 11);
        for generation in [&cache.new, &cache.old] {
            assert!(generation.len() <= 5);
            assert!(generation.values().map(|v| v.1).sum::<usize>() <= 17);
        }
        assert_eq!(cache.bytes, cache.new.values().map(|v| v.1).sum::<usize>());
        assert!(cache.new.keys().all(|k| !cache.old.contains_key(k)));
    }
    cache.put(1, 2, 17);
    cache.put(2, 3, 17);
    assert_eq!(cache.get(1), Some(2));
    cache.put(1, 4, 18);
    assert_eq!(cache.get(1), None);
    assert_eq!(cache.get(2), Some(3));
}

use serde_json::Value;
use std::{cell::RefCell, sync::{Arc, Mutex}};

// The presenter runs on a blocking worker and the diff runs on the caller.
// Transfer the *original* tree between those two synchronous scopes. An Arc
// identity (not a hash) is the key. No cache entry points back to the tree.
// A whole reply or keyed rebuild can take ownership without a clone.
#[derive(Default)]
pub(crate) struct Originals(Vec<(Arc<[u8]>, Value)>);
thread_local! {
    static CURRENT: RefCell<Option<Originals>> = const { RefCell::new(None) };
}

impl Originals {
    pub(crate) fn run<T>(&mut self, f: impl FnOnce() -> T) -> T {
        struct Restore<'a>(&'a mut Originals, Option<Originals>);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                *self.0 = CURRENT.replace(self.1.take()).unwrap();
            }
        }
        let previous = CURRENT.replace(Some(std::mem::take(self)));
        let _restore = Restore(self, previous);
        f()
    }

    fn save(data: &Arc<[u8]>, value: Value) {
        CURRENT.with_borrow_mut(|current| {
            if let Some(batch) = current {
                batch.0.push((data.clone(), value));
            }
        });
    }

    fn take(data: &Arc<[u8]>) -> Option<Value> {
        CURRENT.with_borrow_mut(|current| {
            let batch = current.as_mut()?;
            let i = batch.0.iter().position(|(key, _)| Arc::ptr_eq(key, data))?;
            Some(batch.0.swap_remove(i).1)
        })
    }
}

// A thread-local deflater per blocking worker would pin the high-water
// thread count. Keep at most two scratch sets process-wide. Never hold the
// mutex while serializing, compressing or parsing. Idle trim drains both.
#[derive(Default)]
struct Buffers {
    raw: Vec<u8>,
    output: Vec<u8>,
    encoder: Option<flate2::Compress>,
    decoder: Option<flate2::Decompress>,
}
static POOL: Mutex<Vec<Buffers>> = Mutex::new(Vec::new());

/// Drain only the transient deflate/parse scratch buffers (`POOL`), leaving the
/// bounded hot-decoded tiers (`HOT_PACKED`, `HOT_PROCESSED_BLOCKS`) warm for active clients.
#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
pub(crate) fn release_scratch_buffers() {
    let buffers = std::mem::take(&mut *POOL.lock().unwrap_or_else(|e| e.into_inner()));
    drop(buffers);
}

#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
pub(crate) fn release_buffers() {
    release_scratch_buffers();
    release_hot_packed();
    crate::present::thread::release_hot_processed_blocks();
}

// Bounded hot-decoded tier for active sidebar/snap Packed values so view.delta
// does not repeatedly deflate-decompress + JSON-parse old_snap / new_snap on
// every update. Cleared by trim_when_idle() via release_buffers().
#[derive(Clone, Debug)]
enum HotValue {
    One(Arc<Value>),
    Array(Arc<[Arc<Value>]>),
}

impl HotValue {
    #[inline]
    fn to_owned_value(&self) -> Value {
        match self {
            Self::One(v) => (**v).clone(),
            Self::Array(items) => Value::Array(items.iter().map(|v| (**v).clone()).collect()),
        }
    }

    #[inline]
    fn to_packed_ref(&self) -> PackedRef<'static> {
        match self {
            Self::One(v) => PackedRef::Shared(Arc::clone(v)),
            Self::Array(items) => PackedRef::Owned(Value::Array(items.iter().map(|v| (**v).clone()).collect())),
        }
    }

    #[inline]
    fn as_array_arc(&self) -> Option<Arc<[Arc<Value>]>> {
        match self {
            Self::Array(items) => Some(Arc::clone(items)),
            Self::One(_) => None,
        }
    }
}

struct HotPacked {
    key: std::sync::Weak<[u8]>,
    value: HotValue,
    bytes: usize,
}
static HOT_PACKED: Mutex<Vec<HotPacked>> = Mutex::new(Vec::new());
const HOT_PACKED_BYTES: usize = 16 << 20;
const HOT_PACKED_ITEM_MAX: usize = 8 << 20;
const HOT_PACKED_CAP: usize = 96;

#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
pub(crate) fn release_hot_packed() {
    let entries = std::mem::take(&mut *HOT_PACKED.lock().unwrap_or_else(|e| e.into_inner()));
    drop(entries);
}

#[cfg(test)]
pub(crate) fn hot_packed_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner())
}

fn hot_packed_contains(data: &Arc<[u8]>) -> bool {
    let g = HOT_PACKED.lock().unwrap_or_else(|e| e.into_inner());
    let key = Arc::downgrade(data);
    g.iter().any(|e| e.key.ptr_eq(&key))
}

fn hot_packed_get(data: &Arc<[u8]>) -> Option<HotValue> {
    let mut g = HOT_PACKED.lock().unwrap_or_else(|e| e.into_inner());
    let key = Arc::downgrade(data);
    let pos = g.iter().position(|e| e.key.ptr_eq(&key))?;
    let last = g.len() - 1;
    if pos != last {
        let item = g.remove(pos);
        g.push(item);
    }
    Some(g.last().unwrap().value.clone())
}

fn hot_packed_put(data: &Arc<[u8]>, value: HotValue, bytes: usize) -> HotValue {
    if bytes > HOT_PACKED_ITEM_MAX {
        return value;
    }
    let key = Arc::downgrade(data);
    let mut g = HOT_PACKED.lock().unwrap_or_else(|e| e.into_inner());
    let mut evicted = Vec::new();
    let mut i = 0;
    while i < g.len() {
        if g[i].key.strong_count() == 0 || g[i].key.ptr_eq(&key) {
            evicted.push(g.remove(i));
        } else {
            i += 1;
        }
    }
    let mut total = bytes + g.iter().map(|e| e.bytes).sum::<usize>();
    while g.len() >= HOT_PACKED_CAP || total > HOT_PACKED_BYTES {
        let old = g.remove(0);
        total = total.saturating_sub(old.bytes);
        evicted.push(old);
    }
    g.push(HotPacked { key, value: value.clone(), bytes });
    drop(g);
    if !evicted.is_empty() {
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn_blocking(move || drop(evicted));
        } else {
            drop(evicted);
        }
    }
    value
}

pub enum PackedRef<'a> {
    Borrowed(&'a Value),
    Shared(Arc<Value>),
    Owned(Value),
}

impl std::ops::Deref for PackedRef<'_> {
    type Target = Value;
    #[inline]
    fn deref(&self) -> &Value {
        match self {
            Self::Borrowed(v) => v,
            Self::Shared(v) => v,
            Self::Owned(v) => v,
        }
    }
}

impl PackedRef<'_> {
    #[inline]
    pub fn into_owned(self) -> Value {
        match self {
            Self::Borrowed(v) => v.clone(),
            Self::Shared(v) => Arc::unwrap_or_clone(v),
            Self::Owned(v) => v,
        }
    }
}

fn with_buffers<T>(f: impl FnOnce(&mut Buffers) -> T) -> T {
    let mut buf = POOL.lock().unwrap_or_else(|e| e.into_inner()).pop().unwrap_or_default();
    buf.raw.clear();
    buf.output.clear();
    let result = f(&mut buf);
    if buf.raw.capacity() > 512 << 10 { buf.raw = Vec::new(); }
    if buf.output.capacity() > 128 << 10 { buf.output = Vec::new(); }
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if pool.len() < 2 { pool.push(buf); }
    result
}

impl Buffers {
    fn encode(&mut self) -> Arc<[u8]> {
        use flate2::{Compress, Compression, FlushCompress, Status};
        let encoder = self.encoder.get_or_insert_with(|| Compress::new(Compression::fast(), false));
        encoder.reset();
        self.output.reserve(8192);
        loop {
            let start = encoder.total_in() as usize;
            let status = encoder.compress_vec(&self.raw[start..], &mut self.output, FlushCompress::Finish)
                .expect("internal deflate");
            if status == Status::StreamEnd { break; }
            self.output.reserve(self.output.capacity() + 1);
        }
        Arc::from(self.output.as_slice())
    }

    fn decode(&mut self, data: &[u8], size: usize) -> Value {
        use flate2::{Decompress, FlushDecompress, Status};
        let decoder = self.decoder.get_or_insert_with(|| Decompress::new(false));
        decoder.reset(false);
        self.raw.reserve(size + 1);
        let status = decoder.decompress_vec(data, &mut self.raw, FlushDecompress::Finish)
            .expect("internal deflate stream");
        assert_eq!(status, Status::StreamEnd);
        assert_eq!(self.raw.len(), size);
        serde_json::from_slice(&self.raw).expect("internal JSON")
    }
}

/// Deferred background-compressed payload for `Packed::Pending`.
/// While `live` is `Some`, readers borrow the `Arc<Value>` directly in O(1) with zero
/// decompression; once the background worker stores the compressed `Packed` into `packed`,
/// it clears `live` so the uncompressed JSON tree is freed immediately.
#[derive(Debug)]
pub struct DeferredPack {
    live: Mutex<Option<HotValue>>,
    packed: std::sync::OnceLock<Packed>,
    digest: std::sync::OnceLock<[u8; 32]>,
    bytes: std::sync::atomic::AtomicUsize,
    array_len: Option<u32>,
    is_timeline: bool,
}

/// Lossless, buffered SHA-256 of a `serde_json::Value` preserving exact object key order
/// and numeric representation. Used by `DeferredPack::same_stream` so `view.delta` can skip
/// unchanged `Packed::Pending` sidebar fields without decompressing cold `old_snap` entries.
struct BufHash {
    h: sha2::Sha256,
    buf: [u8; 4096],
    len: usize,
}
impl BufHash {
    #[inline]
    fn new() -> Self {
        use sha2::Digest;
        Self { h: sha2::Sha256::new(), buf: [0u8; 4096], len: 0 }
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        use sha2::Digest;
        if bytes.len() <= self.buf.len() - self.len {
            self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
            return;
        }
        if self.len > 0 {
            self.h.update(&self.buf[..self.len]);
            self.len = 0;
        }
        if bytes.len() >= self.buf.len() {
            self.h.update(bytes);
        } else {
            self.buf[..bytes.len()].copy_from_slice(bytes);
            self.len = bytes.len();
        }
    }
    #[inline]
    fn finish(mut self) -> [u8; 32] {
        use sha2::Digest;
        if self.len > 0 {
            self.h.update(&self.buf[..self.len]);
        }
        self.h.finalize().into()
    }
}

fn feed_value(h: &mut BufHash, v: &Value) {
    match v {
        Value::Null => h.write(&[b'N']),
        Value::Bool(false) => h.write(&[b'F']),
        Value::Bool(true) => h.write(&[b'T']),
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                h.write(&[b'u']);
                h.write(&u.to_le_bytes());
            } else if let Some(i) = n.as_i64() {
                h.write(&[b'i']);
                h.write(&i.to_le_bytes());
            } else if let Some(f) = n.as_f64() {
                h.write(&[b'f']);
                h.write(&f.to_bits().to_le_bytes());
            } else {
                let s = n.to_string();
                h.write(&[b'n']);
                h.write(&(s.len() as u64).to_le_bytes());
                h.write(s.as_bytes());
            }
        }
        Value::String(s) => {
            h.write(&[b'S']);
            h.write(&(s.len() as u64).to_le_bytes());
            h.write(s.as_bytes());
        }
        Value::Array(a) => {
            h.write(&[b'[']);
            h.write(&(a.len() as u64).to_le_bytes());
            for item in a {
                feed_value(h, item);
            }
            h.write(&[b']']);
        }
        Value::Object(m) => {
            h.write(&[b'{']);
            h.write(&(m.len() as u64).to_le_bytes());
            for (k, val) in m {
                h.write(&(k.len() as u64).to_le_bytes());
                h.write(k.as_bytes());
                feed_value(h, val);
            }
            h.write(&[b'}']);
        }
    }
}

fn value_sha256(value: &Value) -> [u8; 32] {
    let mut h = BufHash::new();
    feed_value(&mut h, value);
    h.finish()
}

fn value_sha256_array(items: &[Arc<Value>]) -> [u8; 32] {
    let mut h = BufHash::new();
    h.write(&[b'[']);
    h.write(&(items.len() as u64).to_le_bytes());
    for item in items {
        feed_value(&mut h, item);
    }
    h.write(&[b']']);
    h.finish()
}

fn hot_value_sha256(hv: &HotValue) -> [u8; 32] {
    match hv {
        HotValue::One(v) => value_sha256(v),
        HotValue::Array(items) => value_sha256_array(items),
    }
}

impl DeferredPack {
    fn new(value: Arc<Value>, est_bytes: usize) -> Arc<Self> {
        Self::new_inner(value, est_bytes, false)
    }

    fn new_timeline(value: Arc<Value>, est_bytes: usize) -> Arc<Self> {
        Self::new_inner(value, est_bytes, true)
    }

    fn new_array(items: Arc<[Arc<Value>]>, est_bytes: usize) -> Arc<Self> {
        let array_len = u32::try_from(items.len()).ok();
        Arc::new(Self {
            live: Mutex::new(Some(HotValue::Array(items))),
            packed: std::sync::OnceLock::new(),
            digest: std::sync::OnceLock::new(),
            bytes: std::sync::atomic::AtomicUsize::new(est_bytes),
            array_len,
            is_timeline: false,
        })
    }

    fn new_inner(value: Arc<Value>, est_bytes: usize, is_timeline: bool) -> Arc<Self> {
        let array_len = value.as_array().and_then(|a| u32::try_from(a.len()).ok());
        Arc::new(Self {
            live: Mutex::new(Some(HotValue::One(value))),
            packed: std::sync::OnceLock::new(),
            digest: std::sync::OnceLock::new(),
            bytes: std::sync::atomic::AtomicUsize::new(est_bytes),
            array_len,
            is_timeline,
        })
    }

    fn finish(self: &Arc<Self>) {
        // If only the background worker holds this entry, it was already evicted.
        if Arc::strong_count(self) == 1 {
            return;
        }
        let hv = {
            let g = self.live.lock().unwrap_or_else(|e| e.into_inner());
            g.clone()
        };
        let Some(hv) = hv else { return };
        // Compute digest before clearing `live` so future `same_stream` checks against this
        // settled entry never need to decompress it.
        let _ = self.digest.get_or_init(|| hot_value_sha256(&hv));
        let packed = match &hv {
            HotValue::One(val) => match Packed::pack(val) {
                Some(Packed::Deflated(data, _, size, array_len)) => {
                    let keys = if self.is_timeline {
                        val.as_array().and_then(|a| crate::delta::row_keys(a)).map(Into::into)
                    } else {
                        None
                    };
                    Packed::Deflated(data, keys, size, array_len)
                }
                Some(other) => other,
                None => Packed::Small((**val).clone()),
            },
            HotValue::Array(items) => match Packed::pack_array(items) {
                Some(other) => other,
                None => Packed::Small(hv.to_owned_value()),
            },
        };
        self.bytes.store(packed.bytes(), std::sync::atomic::Ordering::Relaxed);
        // Keep the already-decoded HotValue warm in HOT_PACKED (cleared by trim_when_idle)
        // so active view.delta ticks diff directly in memory without decompressing + JSON-parsing.
        if let Packed::Deflated(ref data, _, _, _) = packed {
            let w = match &hv {
                HotValue::One(val) => crate::json_budget::weight(val),
                HotValue::Array(items) => {
                    items.iter().map(|v| crate::json_budget::weight(v)).sum::<usize>()
                        + items.len() * std::mem::size_of::<Arc<Value>>()
                }
            };
            if w <= HOT_PACKED_ITEM_MAX {
                let _ = hot_packed_put(data, hv, w);
            }
        }
        let _ = self.packed.set(packed);
        *self.live.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    #[inline]
    fn is_hot(&self) -> bool {
        if self.live.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return true;
        }
        match self.packed.get() {
            Some(Packed::Small(_)) => true,
            Some(Packed::Deflated(data, ..)) => hot_packed_contains(data),
            _ => false,
        }
    }

    fn get_digest(&self) -> Option<[u8; 32]> {
        if let Some(&d) = self.digest.get() {
            return Some(d);
        }
        let hv = self.live.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(hv) = hv {
            return Some(*self.digest.get_or_init(|| hot_value_sha256(&hv)));
        }
        self.digest.get().copied()
    }

    fn get(&self) -> std::borrow::Cow<'_, serde_json::Value> {
        if let Some(hv) = self.live.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return std::borrow::Cow::Owned(hv.to_owned_value());
        }
        self.packed.get().expect("packed set before live cleared").get()
    }

    #[inline]
    fn try_get_hot(&self) -> Option<PackedRef<'_>> {
        if let Some(hv) = self.live.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return Some(hv.to_packed_ref());
        }
        self.packed.get().and_then(Packed::try_get_hot)
    }

    #[inline]
    fn try_get_hot_array(&self) -> Option<Arc<[Arc<Value>]>> {
        if let Some(hv) = self.live.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return hv.as_array_arc();
        }
        self.packed.get().and_then(Packed::try_get_hot_array)
    }

    fn get_hot(&self) -> PackedRef<'_> {
        if let Some(hv) = self.live.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return hv.to_packed_ref();
        }
        self.packed.get().expect("packed set before live cleared").get_hot()
    }

    fn bytes(&self) -> usize {
        if let Some(p) = self.packed.get() {
            p.bytes()
        } else {
            self.bytes.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    #[inline]
    fn packed_budget_bytes(&self) -> usize {
        if let Some(p) = self.packed.get() {
            p.bytes()
        } else {
            let est = self.bytes.load(std::sync::atomic::Ordering::Relaxed);
            // Typical JSON timelines deflate 5x-10x; estimate 4x while pending so large active
            // threads are admitted without violating RSS bounds, then switch to exact deflated
            // bytes as soon as `finish()` completes.
            (est / 4).max(est.min(1024))
        }
    }
}

// Immutable, process-local JSON. Small fields stay directly borrowable.
// Large arrays share their encoded bytes across cache slots and revisions.
// Only materialize them for a whole reply or a diff between different IDs.
#[derive(Clone, Debug)]
pub enum Packed {
    Small(serde_json::Value),
    Deflated(Arc<[u8]>, Option<Arc<[u64]>>, usize, Option<u32>),
    Pending(Arc<DeferredPack>),
}

impl From<serde_json::Value> for Packed {
    fn from(value: serde_json::Value) -> Self {
        match Self::pack(&value) {
            Some(Self::Deflated(data, ids, size, array_len)) => {
                Originals::save(&data, value);
                Self::Deflated(data, ids, size, array_len)
            }
            _ => Self::Small(value),
        }
    }
}

pub(crate) fn quick_est_bytes(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::Array(a) => (a.len().saturating_mul(16)).clamp(256, 64 << 10),
        serde_json::Value::Object(m) => (m.len().saturating_mul(32)).clamp(256, 32 << 10),
        _ => 64,
    }
}

impl Packed {
    /// Whether this entry is still waiting on background compression.
    #[inline]
    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending(d) if d.packed.get().is_none())
    }

    /// Pack a sidebar/snap field off the hot path when a Tokio runtime is active:
    /// while compression runs on `spawn_blocking`, `get_hot()` borrows the live `Arc<Value>`
    /// directly in O(1); once packed, the uncompressed tree is released immediately.
    /// Falls back to synchronous `Packed::from` when no Tokio runtime is active.
    pub fn from_hot(value: serde_json::Value) -> Self {
        if !value.is_object() && !value.is_array() {
            return Self::Small(value);
        }
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            let est = quick_est_bytes(&value);
            let deferred = DeferredPack::new(Arc::new(value), est);
            let worker = Arc::clone(&deferred);
            #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
            let pending = crate::memory_bench::Pending::new();
            h.spawn_blocking(move || {
                worker.finish();
                drop(worker);
                #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
                drop(pending);
            });
            return Self::Pending(deferred);
        }
        Self::from(value)
    }

    /// Stage a `serde_json::Value` for background compression in a caller-owned batch
    /// (`spawn_deferred_batch`), avoiding separate `spawn_blocking` tasks per field.
    pub fn new_pending(value: serde_json::Value, work: &mut Vec<Arc<DeferredPack>>) -> Self {
        if !value.is_object() && !value.is_array() {
            return Self::Small(value);
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            let est = quick_est_bytes(&value);
            let deferred = DeferredPack::new(Arc::new(value), est);
            work.push(Arc::clone(&deferred));
            return Self::Pending(deferred);
        }
        Self::from(value)
    }

    /// Stage an array of shared `Arc<Value>` items for background compression in a caller-owned
    /// batch (`spawn_deferred_batch`), enabling zero-deep-clone incremental assembly (`projects`, `jump`)
    /// and O(1) `Arc::ptr_eq` element skips in `view.delta`.
    pub fn new_pending_array(items: Vec<Arc<serde_json::Value>>, work: &mut Vec<Arc<DeferredPack>>) -> Self {
        if tokio::runtime::Handle::try_current().is_ok() {
            let est = (items.len().saturating_mul(16)).clamp(256, 64 << 10);
            let arc: Arc<[Arc<serde_json::Value>]> = Arc::from(items);
            let deferred = DeferredPack::new_array(arc, est);
            work.push(Arc::clone(&deferred));
            return Self::Pending(deferred);
        }
        let arc: Arc<[Arc<serde_json::Value>]> = Arc::from(items);
        match Self::pack_array(&arc) {
            Some(Self::Deflated(data, ids, size, array_len)) => {
                let w = arc.iter().map(|v| crate::json_budget::weight(v)).sum::<usize>()
                    + arc.len() * std::mem::size_of::<Arc<Value>>();
                if w <= HOT_PACKED_ITEM_MAX {
                    let _ = hot_packed_put(&data, HotValue::Array(arc), w);
                }
                Self::Deflated(data, ids, size, array_len)
            }
            Some(other) => other,
            None => Self::Small(Value::Array(arc.iter().map(|v| (**v).clone()).collect())),
        }
    }

    /// Like `from_hot_batch`, but appends deferred packs into `work` so the caller can spawn
    /// one combined `spawn_blocking` task across multiple maps/fields.
    pub fn from_hot_batch_into(
        fields: serde_json::Map<String, serde_json::Value>,
        work: &mut Vec<Arc<DeferredPack>>,
    ) -> Vec<(String, Self)> {
        if tokio::runtime::Handle::try_current().is_err() {
            return fields.into_iter().map(|(k, v)| (k, Self::from(v))).collect();
        }
        let mut out = Vec::with_capacity(fields.len());
        for (k, v) in fields {
            if !v.is_object() && !v.is_array() {
                out.push((k, Self::Small(v)));
            } else {
                let est = quick_est_bytes(&v);
                let deferred = DeferredPack::new(Arc::new(v), est);
                work.push(Arc::clone(&deferred));
                out.push((k, Self::Pending(deferred)));
            }
        }
        out
    }

    /// Spawn a single background `spawn_blocking` task to compress all staged `DeferredPack`s.
    pub fn spawn_deferred_batch(work: Vec<Arc<DeferredPack>>) {
        if work.is_empty() {
            return;
        }
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
            let pending = crate::memory_bench::Pending::new();
            h.spawn_blocking(move || {
                for d in &work {
                    d.finish();
                }
                drop(work);
                #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
                drop(pending);
            });
        } else {
            for d in &work {
                d.finish();
            }
        }
    }

    /// Pack a map of sidebar/snap fields in a single background `spawn_blocking` task
    /// when a Tokio runtime is active, avoiding N separate task spawns and keeping
    /// JSON serialization + deflate off the `present.unified` hot path.
    pub fn from_hot_batch(fields: serde_json::Map<String, serde_json::Value>) -> Vec<(String, Self)> {
        let mut work: Vec<Arc<DeferredPack>> = Vec::with_capacity(fields.len());
        let out = Self::from_hot_batch_into(fields, &mut work);
        Self::spawn_deferred_batch(work);
        out
    }

    /// Pack a pair of already-shared `Arc<Value>` payloads (e.g. `window` and `page_json`
    /// in `WindowPageCache`) in a single detached `spawn_blocking` task so `view.window_for`
    /// never blocks on JSON serialization or deflate compression.
    pub fn from_arc_pair_async(
        a: Arc<serde_json::Value>,
        a_est: usize,
        b: Arc<serde_json::Value>,
        b_est: usize,
    ) -> (Self, Self) {
        let Ok(h) = tokio::runtime::Handle::try_current() else {
            return (Self::from_ref(&a), Self::from_ref(&b));
        };
        let da = DeferredPack::new(a, a_est.max(64));
        let db = DeferredPack::new(b, b_est.max(64));
        let wa = Arc::clone(&da);
        let wb = Arc::clone(&db);
        #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
        let pending = crate::memory_bench::Pending::new();
        h.spawn_blocking(move || {
            wa.finish();
            wb.finish();
            drop(wa);
            drop(wb);
            #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
            drop(pending);
        });
        (Self::Pending(da), Self::Pending(db))
    }

    pub fn timeline(rows: Vec<serde_json::Value>) -> Self {
        let array = serde_json::Value::Array(rows);
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            let est = quick_est_bytes(&array);
            let deferred = DeferredPack::new_timeline(Arc::new(array), est);
            let worker = Arc::clone(&deferred);
            #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
            let pending = crate::memory_bench::Pending::new();
            h.spawn_blocking(move || {
                worker.finish();
                drop(worker);
                #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
                drop(pending);
            });
            return Self::Pending(deferred);
        }
        if let Some(Self::Deflated(data, _, size, array_len)) = Self::pack(&array) {
            let keys = crate::delta::row_keys(array.as_array().unwrap());
            Originals::save(&data, array);
            return Self::Deflated(data, keys.map(Into::into), size, array_len);
        }
        Self::Small(array)
    }

    /// Length of the JSON array without decompressing or parsing `Deflated` streams.
    #[inline]
    pub fn array_len(&self) -> Option<usize> {
        match self {
            Self::Small(v) => v.as_array().map(Vec::len),
            Self::Deflated(_, _, _, len) => len.map(|n| n as usize),
            Self::Pending(d) => d.array_len.map(|n| n as usize),
        }
    }

    /// Check whether `hash` (from `delta::ident_hash`) appears in this timeline's
    /// sorted unique-key table. Returns `None` if no unique-key table is stored;
    /// `Some(false)` proves the key is not present in the array.
    #[inline]
    pub fn contains_key_hash(&self, hash: u64) -> Option<bool> {
        match self {
            Self::Deflated(_, Some(keys), _, _) => Some(keys.binary_search(&hash).is_ok()),
            Self::Pending(d) => d.packed.get().and_then(|p| p.contains_key_hash(hash)),
            _ => None,
        }
    }

    // Unequal hashes prove inequality. A collision or a duplicate key
    // always falls back to the normal structural diff.
    pub fn disjoint(&self, other: &Self) -> bool {
        let a = match self { Self::Pending(d) => d.packed.get().unwrap_or(self), _ => self };
        let b = match other { Self::Pending(d) => d.packed.get().unwrap_or(other), _ => other };
        match (a, b) {
            (Self::Deflated(_, Some(a), _, _), Self::Deflated(_, Some(b), _, _)) =>
                a.iter().all(|key| b.binary_search(key).is_err()),
            _ => false,
        }
    }
    // Equal lossless streams prove equality including object key order.
    // Different streams must still go through the structural diff.
    pub fn same_stream(&self, other: &Self) -> bool {
        fn deflated<'a>(p: &'a Packed) -> Option<&'a Arc<[u8]>> {
            match p {
                Packed::Deflated(a, ..) => Some(a),
                Packed::Pending(d) => match d.packed.get()? {
                    Packed::Deflated(a, ..) => Some(a),
                    _ => None,
                },
                Packed::Small(_) => None,
            }
        }
        if let (Self::Pending(a), Self::Pending(b)) = (self, other) {
            if Arc::ptr_eq(a, b) { return true; }
            if a.array_len != b.array_len { return false; }
            if let (Some(da), Some(db)) = (a.get_digest(), b.get_digest()) {
                return da == db;
            }
        }
        matches!((deflated(self), deflated(other)), (Some(a), Some(b)) if a == b)
    }

    /// Hot-path variant of `same_stream` for `view.delta`: when both `Pending` sides are already
    /// hot in memory (`live` or `HOT_PACKED`) and the new side has no precomputed digest yet,
    /// skip synchronous SHA-256 and let `diff_plain` compare the two in-memory trees directly.
    pub fn same_stream_fast(&self, other: &Self) -> bool {
        if let (Self::Pending(a), Self::Pending(b)) = (self, other) {
            if Arc::ptr_eq(a, b) { return true; }
            if a.array_len != b.array_len { return false; }
            if let (Some(da), Some(db)) = (a.digest.get(), b.digest.get()) {
                return da == db;
            }
            if a.is_hot() && b.is_hot() {
                return false;
            }
        }
        self.same_stream(other)
    }

    /// True while this value is already materialized in memory (`Small`, live `Pending`, or `HOT_PACKED`).
    #[inline]
    #[cfg(test)]
    pub fn is_hot(&self) -> bool {
        match self {
            Self::Small(_) => true,
            Self::Deflated(data, ..) => hot_packed_contains(data),
            Self::Pending(d) => d.is_hot(),
        }
    }

    pub fn from_ref(value: &serde_json::Value) -> Self {
        Self::pack(value).unwrap_or_else(|| Self::Small(value.clone()))
    }
    fn pack(value: &serde_json::Value) -> Option<Self> {
        if !value.is_object() && !value.is_array() || !within_depth(value, 120) {
            return None;
        }
        let array_len = value.as_array().and_then(|a| u32::try_from(a.len()).ok());
        with_buffers(|buf| {
            serde_json::to_writer(&mut buf.raw, value).expect("serialize JSON value");
            (buf.raw.len() >= 1024).then(|| Self::Deflated(buf.encode(), None, buf.raw.len(), array_len))
        })
    }

    fn pack_array(items: &[Arc<serde_json::Value>]) -> Option<Self> {
        struct ArcSliceSer<'a>(&'a [Arc<serde_json::Value>]);
        impl serde::Serialize for ArcSliceSer<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                use serde::ser::SerializeSeq;
                let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
                for item in self.0 {
                    seq.serialize_element(item.as_ref())?;
                }
                seq.end()
            }
        }
        if !items.iter().all(|v| within_depth(v, 119)) {
            return None;
        }
        let array_len = u32::try_from(items.len()).ok();
        with_buffers(|buf| {
            serde_json::to_writer(&mut buf.raw, &ArcSliceSer(items)).expect("serialize JSON array");
            (buf.raw.len() >= 1024).then(|| Self::Deflated(buf.encode(), None, buf.raw.len(), array_len))
        })
    }
}

// A deeply nested value outside serde_json's default decode limit must
// stay live. Never turn it into a cache entry we cannot read back.
fn within_depth(v: &serde_json::Value, left: usize) -> bool {
    if left == 0 { return false; }
    match v {
        serde_json::Value::Array(a) => a.iter().all(|v| within_depth(v, left - 1)),
        serde_json::Value::Object(m) => !m.contains_key("$serde_json::private::Number")
            && m.values().all(|v| within_depth(v, left - 1)),
        _ => true,
    }
}

impl Packed {
    pub fn get(&self) -> std::borrow::Cow<'_, serde_json::Value> {
        match self {
            Self::Small(v) => std::borrow::Cow::Borrowed(v),
            Self::Deflated(data, _, size, _) => std::borrow::Cow::Owned(
                Originals::take(data)
                    .or_else(|| hot_packed_get(data).map(|hv| match hv {
                        HotValue::One(v) => Arc::unwrap_or_clone(v),
                        HotValue::Array(items) => Value::Array(items.iter().map(|v| (**v).clone()).collect()),
                    }))
                    .unwrap_or_else(|| with_buffers(|buf| buf.decode(data, *size)))),
            Self::Pending(d) => d.get(),
        }
    }

    /// Borrow from `Small`, live `Pending`, or `HOT_PACKED` without ever decompressing.
    /// Returns `None` if this entry is cold (`Deflated` and not in `HOT_PACKED`).
    #[inline]
    pub fn try_get_hot(&self) -> Option<PackedRef<'_>> {
        match self {
            Self::Small(v) => Some(PackedRef::Borrowed(v)),
            Self::Deflated(data, _, _, _) => hot_packed_get(data).map(|hv| hv.to_packed_ref()),
            Self::Pending(d) => d.try_get_hot(),
        }
    }

    /// Borrow a shared `Arc<[Arc<Value>]>` array directly from live `Pending` or `HOT_PACKED`
    /// with zero JSON cloning and zero decompression.
    #[inline]
    pub fn try_get_hot_array(&self) -> Option<Arc<[Arc<Value>]>> {
        match self {
            Self::Small(_) => None,
            Self::Deflated(data, _, _, _) => hot_packed_get(data).and_then(|hv| hv.as_array_arc()),
            Self::Pending(d) => d.try_get_hot_array(),
        }
    }

    /// Borrow from `Small` or `HOT_PACKED` without cloning; on a cold miss,
    /// decode once and promote into `HOT_PACKED` when within budget.
    pub fn get_hot(&self) -> PackedRef<'_> {
        match self {
            Self::Small(v) => PackedRef::Borrowed(v),
            Self::Deflated(data, _, size, _) => {
                if let Some(hit) = hot_packed_get(data) {
                    return hit.to_packed_ref();
                }
                let val = Originals::take(data)
                    .unwrap_or_else(|| with_buffers(|buf| buf.decode(data, *size)));
                let w = crate::json_budget::weight(&val);
                if w <= HOT_PACKED_ITEM_MAX {
                    match hot_packed_put(data, HotValue::One(Arc::new(val)), w) {
                        HotValue::One(arc) => PackedRef::Shared(arc),
                        HotValue::Array(items) => PackedRef::Owned(Value::Array(items.iter().map(|v| (**v).clone()).collect())),
                    }
                } else {
                    PackedRef::Owned(val)
                }
            }
            Self::Pending(d) => d.get_hot(),
        }
    }

    pub fn bytes(&self) -> usize {
        match self {
            Self::Small(v) => crate::json_budget::weight(v),
            Self::Deflated(data, ids, _, _) => data.len() + ids.as_ref().map_or(0, |v| v.len() * 8),
            Self::Pending(d) => d.bytes(),
        }
    }

    /// Cache-budget byte weight: exact deflated bytes for `Deflated` and finished `Pending`,
    /// or a conservative deflated estimate (`est / 4`) while a `Pending` deflate is still in flight.
    #[inline]
    pub fn packed_budget_bytes(&self) -> usize {
        match self {
            Self::Small(v) => crate::json_budget::weight(v),
            Self::Deflated(data, ids, _, _) => data.len() + ids.as_ref().map_or(0, |v| v.len() * 8),
            Self::Pending(d) => d.packed_budget_bytes(),
        }
    }
}

#[cfg(test)]
#[test]
fn packed_round_trip_preserves_order_and_unicode() {
    let _hot_guard = hot_packed_test_lock();
    assert!(std::mem::size_of::<Packed>() <= std::mem::size_of::<serde_json::Value>());
    let value = serde_json::json!({"z":["🧩".repeat(4096), 1.25], "a":null});
    let packed = Packed::from(value.clone());
    assert!(packed.bytes() < 1024);
    assert_eq!(packed.array_len(), None);
    assert_eq!(value.to_string(), packed.get().to_string());
    let arr: Vec<Value> = (0..64).map(|i| serde_json::json!({"id": format!("r{i}"), "text": "x".repeat(64)})).collect();
    let tl = Packed::timeline(arr.clone());
    assert_eq!(tl.array_len(), Some(64));
    let hot = Packed::from_hot(Value::Array(arr.clone()));
    assert_eq!(hot.array_len(), Some(64));
    assert_eq!(*hot.get_hot(), Value::Array(arr.clone()));
    release_hot_packed();
    assert_eq!(*hot.get_hot(), Value::Array(arr));
    let mut nested = value;
    for _ in 0..130 { nested = serde_json::Value::Array(vec![nested]); }
    assert!(matches!(Packed::from(nested), Packed::Small(_)));
    // value_sha256 must preserve object key order and numeric type distinction.
    let mut m1 = serde_json::Map::new();
    m1.insert("a".into(), serde_json::json!(1));
    m1.insert("b".into(), serde_json::json!(2));
    let mut m2 = serde_json::Map::new();
    m2.insert("b".into(), serde_json::json!(2));
    m2.insert("a".into(), serde_json::json!(1));
    assert_ne!(value_sha256(&Value::Object(m1)), value_sha256(&Value::Object(m2)));
    assert_ne!(value_sha256(&serde_json::json!(1)), value_sha256(&serde_json::json!(1.0)));
    assert_ne!(value_sha256(&serde_json::json!(1)), value_sha256(&serde_json::json!("1")));
}

