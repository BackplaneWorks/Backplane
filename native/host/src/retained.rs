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

#[test]
fn stale_old_hit_neither_promotes_nor_rotates() {
    let mut cache = Cache::<_, _, 2, 20>::default();
    for i in 0..4 { cache.put(i, i, 10); }
    assert_eq!(cache.get_if(0, |_| false), None);
    assert!(cache.old.contains_key(&1));
    assert_eq!(cache.new.len(), 2);
    assert_eq!(cache.get(0), None);
    assert_eq!(cache.get_if(1, |v| *v == 1), Some(1));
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

pub(crate) fn release_buffers() {
    let buffers = std::mem::take(&mut *POOL.lock().unwrap_or_else(|e| e.into_inner()));
    drop(buffers);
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

// Immutable, process-local JSON. Small fields stay directly borrowable.
// Large arrays share their encoded bytes across cache slots and revisions.
// Only materialize them for a whole reply or a diff between different IDs.
#[derive(Clone, Debug)]
pub enum Packed {
    Small(serde_json::Value),
    Deflated(Arc<[u8]>, Option<Arc<[u64]>>, usize),
}

impl From<serde_json::Value> for Packed {
    fn from(value: serde_json::Value) -> Self {
        match Self::pack(&value) {
            Some(Self::Deflated(data, ids, size)) => {
                Originals::save(&data, value);
                Self::Deflated(data, ids, size)
            }
            _ => Self::Small(value),
        }
    }
}

impl Packed {
    pub fn timeline(rows: Vec<serde_json::Value>) -> Self {
        let array = serde_json::Value::Array(rows);
        if let Some(Self::Deflated(data, _, size)) = Self::pack(&array) {
            let keys = crate::delta::row_keys(array.as_array().unwrap());
            Originals::save(&data, array);
            return Self::Deflated(data, keys.map(Into::into), size);
        }
        Self::Small(array)
    }
    // Unequal hashes prove inequality. A collision or a duplicate key
    // always falls back to the normal structural diff.
    pub fn disjoint(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Deflated(_, Some(a), _), Self::Deflated(_, Some(b), _)) =>
                a.iter().all(|key| b.binary_search(key).is_err()),
            _ => false,
        }
    }
    // Equal lossless streams prove equality including object key order.
    // Different streams must still go through the structural diff.
    pub fn same_stream(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Deflated(a, ..), Self::Deflated(b, ..)) if a == b)
    }

    pub fn from_ref(value: &serde_json::Value) -> Self {
        Self::pack(value).unwrap_or_else(|| Self::Small(value.clone()))
    }
    fn pack(value: &serde_json::Value) -> Option<Self> {
        if !value.is_object() && !value.is_array() || !within_depth(value, 120) {
            return None;
        }
        with_buffers(|buf| {
            serde_json::to_writer(&mut buf.raw, value).expect("serialize JSON value");
            (buf.raw.len() >= 1024).then(|| Self::Deflated(buf.encode(), None, buf.raw.len()))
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
            Self::Deflated(data, _, size) => std::borrow::Cow::Owned(
                Originals::take(data).unwrap_or_else(|| with_buffers(|buf| buf.decode(data, *size)))),
        }
    }
    pub fn bytes(&self) -> usize {
        match self {
            Self::Small(v) => crate::json_budget::weight(v),
            Self::Deflated(data, ids, _) => data.len() + ids.as_ref().map_or(0, |v| v.len() * 8),
        }
    }
}

#[cfg(test)]
#[test]
fn packed_round_trip_preserves_order_and_unicode() {
    let value = serde_json::json!({"z":["🧩".repeat(4096), 1.25], "a":null});
    let packed = Packed::from(value.clone());
    assert!(packed.bytes() < 1024);
    assert_eq!(value.to_string(), packed.get().to_string());
    let mut nested = value;
    for _ in 0..130 { nested = serde_json::Value::Array(vec![nested]); }
    assert!(matches!(Packed::from(nested), Packed::Small(_)));
}

#[test]
fn originals_move_once_and_reloads_remain_exact() {
    let mut originals = Originals::default();
    let mut entries = Vec::new();
    for n in [1000, 20000, 6000] {
        let array = Value::Array((0..n).map(|i| Value::String(format!("row-{i}λ{}", i*i))).collect());
        let address = array.as_array().unwrap().as_ptr() as usize;
        let saved = originals.run(|| Packed::from(array));
        entries.push((saved, address));
    }
    std::thread::spawn(move || {
        originals.run(|| {
            for (saved, address) in entries {
                let original = saved.get().into_owned();
                assert_eq!(original.as_array().unwrap().as_ptr() as usize, address);
                assert_eq!(*saved.get(), original);
            }
        });
        assert!(originals.0.is_empty());
    }).join().unwrap();
}
