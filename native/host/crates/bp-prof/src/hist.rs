//! A fixed log-linear latency histogram: 16 sub-buckets per power of two from 1 µs to ~18 min (relative error under 3.2%), with exact count, sum and max.
//! Bounded memory (498 u32 buckets), O(1) record, mergeable across threads and snapshots, and serialisable sparse so a snapshot only carries the buckets used.
use serde_json::{json, Value};

const SUB_BITS: u32 = 4;
const SUB: usize = 1 << SUB_BITS;
const MIN_EXP: u32 = 10; // 1024 ns
const MAX_EXP: u32 = 40; // ~18 min
pub const NB: usize = 1 + ((MAX_EXP - MIN_EXP + 1) as usize) * SUB;

/// The bucket a duration in ns falls in.
pub fn bucket(ns: u64) -> usize {
    if ns < (1 << MIN_EXP) { return 0 }
    let e = (63 - ns.leading_zeros()).min(MAX_EXP);
    let m = if e == MAX_EXP && ns >= (1u64 << (MAX_EXP + 1)) { SUB as u64 - 1 } else { (ns >> (e - SUB_BITS)) & (SUB as u64 - 1) };
    1 + (e - MIN_EXP) as usize * SUB + m as usize
}
/// The value a bucket stands for (its midpoint), in ns.
pub fn bucket_mid(i: usize) -> u64 {
    if i == 0 { return 512 }
    let (e, m) = ((i - 1) / SUB + MIN_EXP as usize, (i - 1) % SUB);
    let low = ((SUB + m) as u64) << (e as u32 - SUB_BITS);
    low + (1u64 << (e as u32 - SUB_BITS)) / 2
}

#[derive(Clone)]
pub struct Hist { pub n: u64, pub sum: u64, pub max: u64, pub b: Box<[u32; NB]> }
impl Default for Hist { fn default() -> Self { Hist { n: 0, sum: 0, max: 0, b: Box::new([0; NB]) } } }
impl Hist {
    #[inline]
    pub fn add(&mut self, ns: u64) { self.n += 1; self.sum = self.sum.saturating_add(ns); if ns > self.max { self.max = ns } let i = bucket(ns); self.b[i] = self.b[i].saturating_add(1); }
    pub fn merge(&mut self, o: &Hist) { self.n += o.n; self.sum = self.sum.saturating_add(o.sum); self.max = self.max.max(o.max); for (a, b) in self.b.iter_mut().zip(o.b.iter()) { *a = a.saturating_add(*b) } }
    pub fn merge_sparse(&mut self, n: u64, sum: u64, max: u64, sparse: &[(u16, u32)]) {
        self.n += n; self.sum = self.sum.saturating_add(sum); self.max = self.max.max(max);
        for &(i, c) in sparse { if (i as usize) < NB { self.b[i as usize] = self.b[i as usize].saturating_add(c) } }
    }
    pub fn sparse(&self) -> Vec<(u16, u32)> { self.b.iter().enumerate().filter(|(_, c)| **c > 0).map(|(i, c)| (i as u16, *c)).collect() }
    /// Nearest-rank quantile in ns (a bucket midpoint, never past the exact max).
    pub fn q(&self, q: f64) -> u64 {
        if self.n == 0 { return 0 }
        let rank = ((q * self.n as f64).ceil() as u64).clamp(1, self.n); if rank == self.n { return self.max }
        let mut seen = 0u64;
        for (i, c) in self.b.iter().enumerate() { seen += *c as u64; if seen >= rank { return bucket_mid(i).min(self.max) } }
        self.max
    }
    /// How many values were above `ns` (exact at bucket edges, the straddling bucket counted by proportion).
    pub fn above(&self, ns: u64) -> u64 {
        let k = bucket(ns); let mut n: u64 = self.b[k + 1..].iter().map(|c| *c as u64).sum();
        if k > 0 { let (lo, hi) = (bucket_mid(k) - half(k), bucket_mid(k) + half(k)); if hi > lo && ns < hi { n += (self.b[k] as u64 * (hi - ns.max(lo))) / (hi - lo) } }
        n
    }
    pub fn to_json(&self) -> Value { json!({"n": self.n, "sum_ns": self.sum, "max_ns": self.max, "b": self.sparse().iter().map(|(i, c)| json!([i, c])).collect::<Vec<_>>()}) }
    pub fn from_json(v: &Value) -> Hist {
        let mut h = Hist::default();
        let sp: Vec<(u16, u32)> = v["b"].as_array().map(|a| a.iter().filter_map(|p| Some((p[0].as_u64()? as u16, p[1].as_u64()? as u32))).collect()).unwrap_or_default();
        h.merge_sparse(v["n"].as_u64().unwrap_or(0), v["sum_ns"].as_u64().unwrap_or(0), v["max_ns"].as_u64().unwrap_or(0), &sp); h
    }
}
fn half(i: usize) -> u64 { if i == 0 { 512 } else { (1u64 << (((i - 1) / SUB + MIN_EXP as usize) as u32 - SUB_BITS)) / 2 } }

