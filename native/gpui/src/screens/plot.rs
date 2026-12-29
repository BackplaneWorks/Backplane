//! Board and schematic plots from the hub: a binary CBOR frame
//! `{t:"plot", key, fam, cs, box, edge, thick}` or `{key, none}`. `cs` lists each chunk as the index of one the client holds (the last
//! plot applied) or the chunk itself `{l layer, c colour, a alpha, m mode, w width, d varints, own? file colour}`; applying it is `Plot.apply`, so
//! `held` mirrors what the hub thinks this connection holds. Nothing is decided here: which chunks, their order, colour and
//! opacity come from the hub. Pure; decoded chunks are capsules (strokes) and fan triangles (fills), in micrometres.
use std::{collections::{BTreeMap, HashMap, VecDeque}, sync::{Arc, Mutex, OnceLock}};

pub(crate) const MAX_CHUNK_CACHE: usize = 512;

// Displayed frames own the geometry. An indexed delta base and the hash
// cache share one compact copy of the source, even across multiple frames.
const CHUNK_BYTES: usize = 1 << 20;

#[derive(Clone, Copy)]
struct Header { authored: bool, layer: u32, color: u32, alpha: f32, mode: i64, width: i64 }
impl Header {
    fn read(o: &C) -> Self {
        let g = |k: &str, d: i64| o.get(k).and_then(C::int).unwrap_or(d);
        Self { authored: g("own", 0) == 1, layer: g("l", 0) as u32, color: g("c", 0) as u32,
            alpha: g("a", 255) as f32 / 255., mode: g("m", 1), width: g("w", 0) }
    }
}

struct SavedChunk {
    live: Mutex<std::sync::Weak<Chunk>>,
    header: Header,
    data: Box<[u8]>,
}
impl SavedChunk {
    fn from_wire(o: &mut C) -> Self {
        let header = Header::read(o);
        let data = match o {
            C::Map(m) => match m.remove("d") { Some(C::Bytes(d)) => d.into_boxed_slice(), _ => Box::default() },
            _ => Box::default(),
        };
        Self { live: Mutex::default(), header, data }
    }
    fn geometry(&self) -> Arc<Chunk> {
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(chunk) = live.upgrade() { return chunk; }
        let chunk = Arc::new(Chunk::expand(self.header, &self.data));
        *live = Arc::downgrade(&chunk);
        chunk
    }
}

#[derive(Default)]
struct ChunkCache {
    map: HashMap<String, Arc<SavedChunk>>,
    order: VecDeque<String>,
    bytes: usize,
    // A split watch may deliver two frames. Installing the first must not
    // invalidate a hash the client offered for the second.
    advertised: HashMap<String, Arc<SavedChunk>>,
    expires: Option<std::time::Instant>,
}

impl ChunkCache {
    fn insert(&mut self, hash: &str, entry: Arc<SavedChunk>) {
        self.expire(std::time::Instant::now());
        if hash.len() != 16 || entry.data.len() > CHUNK_BYTES { return; }
        if let Some(old) = self.map.remove(hash) {
            self.bytes -= old.data.len();
            self.order.retain(|h| h != hash);
        }
        while self.order.len() >= MAX_CHUNK_CACHE || self.bytes + entry.data.len() > CHUNK_BYTES {
            let Some(old) = self.order.pop_front() else { break };
            if let Some(removed) = self.map.remove(&old) { self.bytes -= removed.data.len(); }
        }
        self.bytes += entry.data.len();
        self.order.push_back(hash.to_owned());
        self.map.insert(hash.to_owned(), entry);
    }
    fn advertise(&mut self) -> Vec<String> {
        // Frames carry no request ID. Preserve outstanding promises and
        // add the newest hashes to the same bounded set on overlapping watches.
        self.expire(std::time::Instant::now());
        let mut bytes: usize = self.advertised.values().map(|v| v.data.len()).sum();
        for hash in self.order.iter().rev() {
            if self.advertised.contains_key(hash) { continue; }
            let entry = &self.map[hash];
            if self.advertised.len() >= 2 * MAX_CHUNK_CACHE || bytes + entry.data.len() > 2 * CHUNK_BYTES { continue; }
            bytes += entry.data.len();
            self.advertised.insert(hash.clone(), entry.clone());
        }
        if !self.advertised.is_empty() {
            self.expires = Some(std::time::Instant::now() + std::time::Duration::from_secs(30));
        }
        self.advertised.keys().cloned().collect()
    }
    fn expire(&mut self, now: std::time::Instant) {
        if self.expires.is_some_and(|t| now >= t) {
            self.advertised.clear();
            self.expires = None;
        }
    }
    fn get(&mut self, hash: &str) -> Option<Arc<SavedChunk>> {
        self.expire(std::time::Instant::now());
        self.map.get(hash).or_else(|| self.advertised.get(hash)).cloned()
    }
}

fn chunk_cache() -> &'static Mutex<ChunkCache> {
    static CACHE: OnceLock<Mutex<ChunkCache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn saved_by_hash(hash: &str) -> Option<Arc<SavedChunk>> {
    chunk_cache().lock().unwrap_or_else(|e| e.into_inner()).get(hash)
}

#[cfg(test)]
fn cache_decoded(hash: &str, chunk: &Arc<Chunk>, source: &C) {
    let mut saved = SavedChunk::from_wire(&mut source.clone());
    saved.live = Mutex::new(Arc::downgrade(chunk));
    chunk_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(hash, Arc::new(saved));
}

#[cfg(test)]
fn get_cached_chunk(hash: &str) -> Option<Arc<Chunk>> { Some(saved_by_hash(hash)?.geometry()) }

/// Persistent 16-hex chunk hashes held across board switches (`keptChunks` on `kicad.watch`).
pub fn kept_chunk_hashes() -> Vec<String> {
    let mut cache = chunk_cache().lock().unwrap_or_else(|e| e.into_inner());
    cache.advertise()
}

/// A CBOR value as far as plots use it (no tags: a frame's dictionary words are plain keys 1 and 31 for "t" and "key").
#[derive(Clone, Debug, PartialEq)]
pub enum C { U(i64), Bool(bool), Bytes(Vec<u8>), Text(String), Arr(Vec<C>), Map(BTreeMap<String, C>) }

impl C {
    pub fn get(&self, k: &str) -> Option<&C> { if let C::Map(m) = self { m.get(k) } else { None } }
    pub fn int(&self) -> Option<i64> { if let C::U(n) = self { Some(*n) } else { None } }
    pub fn bool(&self) -> Option<bool> { if let C::Bool(b) = self { Some(*b) } else { None } }
    pub fn text(&self) -> Option<&str> { if let C::Text(s) = self { Some(s) } else { None } }
}

const MAX_NODES: usize = 400_000;

/// Decode one CBOR item; None for anything outside the subset or truncated.
pub fn decode(b: &[u8]) -> Option<C> {
    struct R<'a> { b: &'a [u8], i: usize, nodes: usize }
    impl R<'_> {
        fn arg(&mut self, ai: u8) -> Option<usize> {
            Some(match ai {
                0..=23 => ai as usize,
                24 => { let v = *self.b.get(self.i)? as usize; self.i += 1; v }
                25 => { let s = self.b.get(self.i..self.i.checked_add(2)?)?; self.i += 2; ((s[0] as usize) << 8) | s[1] as usize }
                26 => { let s = self.b.get(self.i..self.i.checked_add(4)?)?; self.i += 4; u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize }
                _ => return None,
            })
        }
        fn item(&mut self, depth: usize) -> Option<C> {
            self.nodes += 1;
            if depth > 32 || self.nodes > MAX_NODES { return None; }
            let h = *self.b.get(self.i)?; self.i += 1;
            let n = self.arg(h & 31)?;
            Some(match h >> 5 {
                0 => C::U(n as i64),
                1 => C::U(-1 - n as i64),
                2 => { let s = self.b.get(self.i..self.i.checked_add(n)?)?; self.i += n; C::Bytes(s.to_vec()) }
                3 => { let s = self.b.get(self.i..self.i.checked_add(n)?)?; self.i += n; C::Text(String::from_utf8_lossy(s).into_owned()) }
                4 => { if n > self.b.len() { return None; } let mut a = Vec::with_capacity(n.min(4096)); for _ in 0..n { a.push(self.item(depth + 1)?); } C::Arr(a) }
                5 => {
                    if n > self.b.len() { return None; }
                    let mut m = BTreeMap::new();
                    for _ in 0..n {
                        let k = match self.item(depth + 1)? { C::Text(s) => s, C::U(1) => "t".into(), C::U(31) => "key".into(), C::U(k) => k.to_string(), _ => return None };
                        m.insert(k, self.item(depth + 1)?);
                    }
                    C::Map(m)
                }
                7 if n == 20 => C::Bool(false),
                7 if n == 21 => C::Bool(true),
                _ => return None,
            })
        }
    }
    let mut r = R { b, i: 0, nodes: 0 };
    let v = r.item(0)?;
    (r.i == b.len()).then_some(v)
}

/// Is this binary frame a plot? A map whose first key is 1 ("t") with the text "plot".
pub fn is_plot(d: &[u8]) -> bool { d.len() > 7 && (0xA0..=0xB7).contains(&d[0]) && d[1] == 1 && d[2..7] == [0x64, b'p', b'l', b'o', b't'] }

struct Varints<'a> { b: &'a [u8], i: usize, ok: bool }
impl Varints<'_> {
    fn more(&self) -> bool { self.ok && self.i < self.b.len() }
    fn next(&mut self) -> u32 {
        let mut acc = 0u32;
        for k in 0..5 {
            let Some(&v) = self.b.get(self.i) else { self.ok = false; return 0 };
            self.i += 1;
            let shift = 7 * k;
            if shift >= 28 && v & 0xF0 != 0 { self.ok = false; return 0 }
            acc |= ((v & 127) as u32) << shift;
            if v < 128 { return acc }
        }
        self.ok = false; 0
    }
    fn signed(&mut self) -> i32 { let z = self.next(); ((z >> 1) as i32) ^ -((z & 1) as i32) }
}

/// One chunk, decoded once: strokes as capsules (ax ay bx by r) and fills as fan triangles (6 floats each), micrometres.
#[derive(Debug, Default, PartialEq)]
pub struct Chunk { pub authored: bool, pub layer: u32, pub color: u32, pub alpha: f32, pub own: bool, pub caps: Vec<f32>, pub tris: Vec<f32>, pub polys: Vec<Vec<f32>>,
    /// Precomputed per-polygon bounding boxes (micrometres, aligned with `polys`) and chunk-wide AABB (`has_bbox` = true when populated),
    /// enabling O(1) viewport culling at deep zoom without scanning every polygon vertex.
    pub poly_bboxes: Vec<[f32; 4]>, pub bbox: [f32; 4], pub has_bbox: bool,
    /// What a tap can pick: each piece's info index (its line in the hub's info file), its box and its points (`pts[at..at+n]`, x y pairs) as a dot, a stroke or a fill.
    pub pieces: Vec<Piece>, pub pts: Vec<f32>, pub r: f32 }
/// kind: 0 a fill (polygon), 1 a stroke (polyline of radius `Chunk::r`), 2 a dot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece { pub info: u32, pub bbox: [f32; 4], pub at: u32, pub n: u32, pub kind: u8 }

impl Chunk {
    #[cfg(test)]
    pub fn decode(o: &C) -> Chunk {
        let data = match o.get("d") { Some(C::Bytes(b)) => b.as_slice(), _ => &[] };
        Self::expand(Header::read(o), data)
    }
    fn expand(h: Header, data: &[u8]) -> Chunk {
        let mode = h.mode;
        let mut c = Chunk { layer: h.layer, color: h.color, alpha: h.alpha,
            authored: h.authored, own: h.authored || (mode == 0 && h.width != 0), ..Default::default() };
        let r = h.width as f32 / 2.; c.r = r;
        let mut v = Varints { b: data, i: 0, ok: true };
        let (mut px, mut py) = (0i32, 0i32);
        let mut cb = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let mut pts: Vec<f32> = Vec::new();
        while v.more() {
            let consumed = v.i;
            let info = v.next();
            if !v.ok { break; }
            // Sample the actual varint density. On long runs of short
            // strokes this avoids repeatedly reallocating all three buffers.
            if c.pieces.len() == 16 && mode != 0 {
                let remaining = data.len().saturating_sub(consumed);
                let more = |used: usize| (remaining.saturating_mul(used) / consumed).min(16384);
                c.pieces.reserve_exact(more(c.pieces.len()));
                c.pts.reserve_exact(more(c.pts.len()));
                c.caps.reserve_exact(more(c.caps.len()));
            }
            pts.clear();
            let mut is_poly = false;
            if mode == 2 {
                let dx = v.signed();
                let dy = v.signed();
                if !v.ok { break; }
                px = px.wrapping_add(dx);
                py = py.wrapping_add(dy);
                let (x, y) = (px as f32, py as f32);
                pts.extend([x, y]);
                c.caps.extend([x, y, x, y, r]);
            } else {
                let n = v.next() as usize;
                if !v.ok { break; }
                let count = n.min(1 << 20);
                for _ in 0..count {
                    if !v.more() { break; }
                    let dx = v.signed();
                    let dy = v.signed();
                    if !v.ok { break; }
                    px = px.wrapping_add(dx);
                    py = py.wrapping_add(dy);
                    pts.push(px as f32); pts.push(py as f32);
                }
                if mode == 0 {
                    normalize_poly_winding(&mut pts);
                    fan_normalized(&pts, &mut c.tris);
                    if pts.len() >= 6 { c.polys.push(pts.clone()); is_poly = true; }
                } else {
                    path(&pts, r, &mut c.caps);
                }
            }
            if !pts.is_empty() {
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for q in pts.chunks_exact(2) { x0 = x0.min(q[0]); x1 = x1.max(q[0]); y0 = y0.min(q[1]); y1 = y1.max(q[1]); }
                if is_poly { c.poly_bboxes.push([x0, y0, x1, y1]); }
                let kind = if mode == 2 || pts.len() == 2 { 2 } else if mode == 0 { 0 } else { 1 };
                // a fill's box is its outline's (a tint's `w` is its colour, not a width: padded by it, a comparison's mark boxed the whole world)
                let r = if mode == 0 { 0. } else { r };
                let pbox = [x0 - r, y0 - r, x1 + r, y1 + r];
                cb = [cb[0].min(pbox[0]), cb[1].min(pbox[1]), cb[2].max(pbox[2]), cb[3].max(pbox[3])];
                if let (Ok(at), Ok(n_pts)) = (u32::try_from(c.pts.len()), u32::try_from(pts.len() / 2)) {
                    c.pieces.push(Piece { info, bbox: pbox, at, n: n_pts, kind });
                    c.pts.extend_from_slice(&pts);
                }
            }
        }
        if cb[0] <= cb[2] && cb[1] <= cb[3] { c.bbox = cb; c.has_bbox = true; }
        c
    }
}

fn path(p: &[f32], r: f32, caps: &mut Vec<f32>) {
    if p.len() == 2 { caps.extend([p[0], p[1], p[0], p[1], r]); return; }
    if p.len() < 4 { return; }
    caps.reserve((p.len() / 2 - 1) * 5);
    let mut k = 2;
    while k + 1 < p.len() { caps.extend_from_slice(&[p[k - 2], p[k - 1], p[k], p[k + 1], r]); k += 2; }
}
/// Signed twice-area of a flat `[x0, y0, x1, y1, ...]` polygon, accumulated in f64 shifted by
/// the first vertex so large board offsets (e.g. 150,000 um) never lose sign precision on small teardrops.
pub fn poly_signed_area2(p: &[f32]) -> f64 {
    let n = p.len() / 2;
    if n < 3 { return 0.0; }
    let (x0, y0) = (p[0] as f64, p[1] as f64);
    let mut area = 0.0f64;
    for k in 0..n {
        let j = (k + 1) % n;
        area += (p[2 * k] as f64 - x0) * (p[2 * j + 1] as f64 - y0)
            - (p[2 * j] as f64 - x0) * (p[2 * k + 1] as f64 - y0);
    }
    area
}
/// Normalize a flat `[x0, y0, ...]` polygon ring to positive signed area (CW in KiCad Y-down),
/// preserving fractured-ring holes while ensuring overlapping fills union cleanly under nonzero fill.
pub fn normalize_poly_winding(p: &mut [f32]) {
    if poly_signed_area2(p) < 0.0 {
        let n = p.len() / 2;
        for k in 0..n / 2 {
            let j = n - 1 - k;
            p.swap(2 * k, 2 * j);
            p.swap(2 * k + 1, 2 * j + 1);
        }
    }
}
/// A polygon already normalized to non-negative signed area (`normalize_poly_winding`) as a triangle fan.
fn fan_normalized(p: &[f32], tris: &mut Vec<f32>) {
    let n = p.len() / 2;
    if n < 3 { return; }
    tris.reserve((n - 2) * 6);
    for k in 1..n - 1 {
        tris.extend([p[0], p[1], p[2 * k], p[2 * k + 1], p[2 * (k + 1)], p[2 * (k + 1) + 1]]);
    }
}

/// What the viewer draws: chunks in paint order, the plot's box, or why there is nothing.
#[derive(Clone, Debug, Default)]
/// `note`: the line the hub sends with a plot (a Gerber set's: where it is, its age against the board, what did not read, how it compares), `warn` amber.
pub struct Frame { pub key: String, pub fam: String, pub bbox: [f32; 4], pub chunks: Vec<Arc<Chunk>>, pub none: String, pub retryable: Option<bool>, pub note: String, pub warn: bool }

#[derive(Clone, Debug, Default)]
struct SheetTree {
    seq: u64,
    rows: Vec<Sheet>,
    refs: Vec<(String, Vec<String>)>,
}

/// The chunks this client holds per source (a delta names its `base` source; a Split watches a schematic and a board at once), the newest frame
/// (`frame`, the one Board and Schematic draw) and each source's own (`frames`, what a Split's panes draw).
#[derive(Default)]
pub struct Store {
    ids: std::collections::HashMap<String, String>,
    // One automatic request per failed chain. Versioned hubs can resend
    // an individual source without changing the focused pane or history.
    recovering: std::collections::HashMap<String, bool>,
    request_full: Option<String>,
    pub sheets: Vec<Sheet>,
    /// Each sheet file's component references, for locating a component by name.
    pub sheet_refs: Vec<(String, Vec<String>)>,
    /// Sheet hierarchies keyed by `(norm_root, slot)` so late frames from another project root
    /// or tile never overwrite the active project's hierarchy.
    sheet_trees: HashMap<(String, String), SheetTree>,
    held: HashMap<String, Vec<Arc<SavedChunk>>>,
    held_key: String,
    held_order: VecDeque<String>,
    hot: VecDeque<(String, Vec<Arc<Chunk>>)>,
    pub frame: Option<Frame>,
    pub frames: HashMap<String, Frame>,
    /// Frame keys, newest last, bounded by MAX_FRAMES.
    order: VecDeque<String>,
    /// Retry start times, cleared on a reply for that key or after 15 seconds.
    pub retrying: HashMap<String, std::time::Instant>,
}

const MAX_SOURCES: usize = 64;
const INACTIVE_FRAME_BYTES: usize = 8 << 20;
fn geometry_bytes(chunks: &Vec<Arc<Chunk>>) -> usize {
    fn size<T>(v: &Vec<T>) -> usize { v.capacity() * size_of::<T>() }
    size(chunks) + chunks.iter().map(|c| {
        size_of::<Chunk>() + size(&c.caps) + size(&c.tris) + size(&c.polys)
            + c.polys.iter().map(size).sum::<usize>() + size(&c.poly_bboxes) + size(&c.pieces) + size(&c.pts)
    }).sum::<usize>()
}
const COLD_SOURCE_BYTES: usize = 4 << 20;
/// The most sources whose last frame is kept to draw again at once (a thread switched back to): their chunks are shared with the chunk cache,
/// so a kept frame costs its list of chunk pointers and whatever chunks only it still holds.
pub(crate) const MAX_FRAMES: usize = 12;

fn source_family(key: &str) -> (&str, &str) {
    let mut it = key.splitn(3, '|');
    (it.next().unwrap_or(""), it.next().unwrap_or(""))
}

impl Store {
    /// Keep `f` as its source's last frame, the oldest other source's let go past MAX_FRAMES (never the frame on show).
    fn keep(&mut self, key: String, f: Frame) {
        self.order.retain(|k| *k != key);
        self.order.push_back(key.clone());
        self.touch(&key, &f);
        self.frames.insert(key, f);
        let mut bytes: usize = self.order.iter().rev().skip(2)
            .map(|k| geometry_bytes(&self.frames[k].chunks)).sum();
        while self.order.len() > MAX_FRAMES || bytes > INACTIVE_FRAME_BYTES {
            let shown = self.frame.as_ref().map(|f| f.key.as_str());
            let Some(i) = self.order.iter().position(|k| Some(k.as_str()) != shown) else { break };
            if i + 2 >= self.order.len() { break; }
            if let Some(old) = self.order.remove(i) {
                if let Some(frame) = self.frames.remove(&old) { bytes = bytes.saturating_sub(geometry_bytes(&frame.chunks)); }
            }
        }
    }
    // Keep the last two geometries hot after retain_keys removes a
    // display frame. They remain unreachable through frame_for.
    fn touch(&mut self, key: &str, frame: &Frame) {
        self.hot.retain(|(k, _)| k != key);
        if !frame.chunks.is_empty() { self.hot.push_back((key.into(), frame.chunks.clone())); }
        while self.hot.len() > 2 { self.hot.pop_front(); }
        self.touch_held(key);
    }
    fn touch_held(&mut self, key: &str) {
        self.held_order.retain(|k| k != key);
        if self.held.contains_key(key) { self.held_order.push_back(key.into()); }
    }
    /// A thread switched to shows `key`: its last frame is drawn at once when this window still holds it (the hub's watch of it follows and its
    /// frame replaces this one: stale while it revalidates, as the thread cache is). A failed frame (`none`) is not shown again: its page asks
    /// afresh. True when the frame on show changed.
    pub fn show_kept(&mut self, key: &str) -> bool {
        if key.is_empty() || self.frame.as_ref().is_some_and(|f| f.key == key) { return false }
        let Some(f) = self.frames.get(key).filter(|f| f.none.is_empty() && !f.chunks.is_empty()).cloned() else { return false };
        self.order.retain(|k| k != key); self.order.push_back(key.to_string());
        self.touch(key, &f);
        self.frame = Some(f);
        true
    }
    /// Drop displayed frames the acknowledged watch set no longer streams.
    /// Older hubs carry the previous source across step/Live switches. Keep
    /// their bounded delta bases for compatibility, and keep
    /// `self.frame` when switching between versions of the same file family so stepping does not
    /// blink to "Loading…".
    pub fn retain_keys(&mut self, keys: &[String]) {
        // Leaving plots entirely releases the hot pair too. A switch
        // with a successor key keeps both decoded boards reusable.
        if keys.is_empty() { self.hot.clear(); }
        self.frames.retain(|key, _| keys.contains(key));
        self.order.retain(|key| keys.contains(key));
        self.retrying.retain(|key, _| keys.contains(key));
        self.recovering.retain(|key, _| keys.contains(key));
        if self.frame.as_ref().is_some_and(|frame| {
            !keys.contains(&frame.key) && {
                let ff = source_family(&frame.key);
                !keys.iter().any(|k| {
                    let kf = source_family(k);
                    !ff.0.is_empty() && ff == kf
                })
            }
        }) {
            self.frame = None;
        }
        self.bound_held("");
    }
    // Active watch keys and the source carried into the next delta are
    // protocol state. Only inactive, unreferenced sources are evictable.
    fn bound_held(&mut self, base: &str) {
        let mut bytes = 0;
        let mut count = self.held.len();
        let mut evict = Vec::new();
        for key in self.held_order.iter().rev() {
            if key == &self.held_key || key == base || self.frames.contains_key(key)
                || self.frame.as_ref().is_some_and(|f| f.key == *key) { continue; }
            let Some(chunks) = self.held.get(key) else { continue };
            let cost = key.capacity() + chunks.capacity() * size_of::<Arc<SavedChunk>>()
                + chunks.iter().map(|c| c.data.len() + size_of::<SavedChunk>()).sum::<usize>();
            if cost > COLD_SOURCE_BYTES - bytes {
                evict.push(key.clone());
                count -= 1;
            } else { bytes += cost; }
        }
        for key in evict { self.held.remove(&key); }
        self.held_order.retain(|key| {
            if !self.held.contains_key(key) { return false; }
            if count <= MAX_SOURCES || key == &self.held_key || key == base || self.frames.contains_key(key)
                || self.frame.as_ref().is_some_and(|f| f.key == *key) { return true; }
            count -= 1;
            self.held.remove(key);
            false
        });
    }
    pub(super) fn take_recovery(&mut self) -> Option<String> { self.request_full.take() }
    pub(super) fn can_resync(&self, key: &str) -> bool { self.recovering.get(key) == Some(&true) }
    pub(super) fn fail(&mut self, key: String, fam: String, why: &str, retryable: Option<bool>) {
        self.retrying.remove(&key);
        self.ids.remove(&key); self.held.remove(&key); self.touch_held(&key); if self.held_key == key { self.held_key.clear(); }
        let f = Frame { key: key.clone(), fam, none: why.to_string(), retryable, ..Default::default() };
        if !key.is_empty() { self.keep(key, f.clone()); } else { self.held.clear(); self.held_order.clear(); self.hot.clear(); self.frames.clear(); self.order.clear(); }
        self.frame = Some(f);
    }
    /// A frame the client will not take (over its size limit): said, not left on Loading.
    /* i18n-ok: kept in English in the frame; viewer.rs draws it through trs */ pub fn too_big(&mut self, bytes: usize) { self.fail(String::new(), String::new(), &format!("This plot is {} MB, too large to show here.", bytes >> 20), Some(false)); }
    /// Apply a `sheets` frame from the hub, guarding against stale out-of-order generations
    /// and keying hierarchies by `(norm_root, slot)` so late frames from another root never clobber the active tree.
    pub fn receive_sheets(&mut self, root: String, slot: String, seq: u64, rows: &str, boxes: &str, refs: &str) {
        let parsed_rows = sheet_rows_with_boxes(rows, boxes);
        let parsed_refs = sheet_refs(refs);
        let key = (norm_root(&root), slot.clone());
        if let Some(prev) = self.sheet_trees.get(&key) {
            if seq > 0 && prev.seq > 0 && seq < prev.seq {
                return;
            }
        } else if self.sheet_trees.len() >= 64 {
            self.sheet_trees.clear();
        }
        if slot.is_empty() {
            self.sheets = parsed_rows.clone();
            self.sheet_refs = parsed_refs.clone();
        }
        self.sheet_trees.insert(key, SheetTree { seq, rows: parsed_rows, refs: parsed_refs });
    }
    /// Reset generation floors on hub reconnect/restart so fresh `gen=1` sheet frames are accepted.
    pub fn reset_sheet_gens(&mut self) {
        for t in self.sheet_trees.values_mut() { t.seq = 0; }
    }
    /// Sheets and refs applicable to a live schematic canvas (`tile_id` if docked in a tile, and `frame_key`).
    /// Returns empty for historical (`git\t...`) and comparison (`diff\n...`) frames so sheet actions never
    /// silently jump from a revision/diff view to live artwork, and avoids falling back to unrelated trees.
    pub fn sheets_for(&self, tile_id: Option<&str>, frame_key: &str) -> (&[Sheet], &[(String, Vec<String>)]) {
        let mut it = frame_key.splitn(3, '|');
        let kind = it.next().unwrap_or("");
        let frame_root = it.next().unwrap_or("");
        let frame_path = it.next().unwrap_or("");
        if kind != "1" || frame_path.starts_with("git\t") || frame_path.starts_with("diff\n") {
            return (&[], &[]);
        }
        let rk = norm_root(frame_root);
        let fits = |rows: &[Sheet]| -> bool {
            if rows.is_empty() { return false; }
            if frame_path.is_empty() { return true; }
            rows.iter().any(|s| sheet_path_matches(&s.file, frame_path, frame_root))
        };
        if let Some(tid) = tile_id {
            if let Some(t) = self.sheet_trees.get(&(rk.clone(), tid.to_string())) {
                if fits(&t.rows) { return (&t.rows, &t.refs); }
            }
            // Only fall back to the same root's standalone tree if the frame's actual file belongs to it.
            if !frame_path.is_empty() {
                if let Some(t) = self.sheet_trees.get(&(rk, String::new())) {
                    if fits(&t.rows) { return (&t.rows, &t.refs); }
                }
            }
            return (&[], &[]);
        }
        if let Some(t) = self.sheet_trees.get(&(rk, String::new())) {
            if fits(&t.rows) { return (&t.rows, &t.refs); }
        }
        if frame_root.is_empty() || self.sheet_trees.len() == 1 {
            if let Some(t) = self.sheet_trees.get(&(String::new(), String::new())) {
                if fits(&t.rows) { return (&t.rows, &t.refs); }
            }
        }
        (&[], &[])
    }
    /// The newest frame of the source named `key`.
    pub fn frame_for(&self, key: &str) -> Option<&Frame> { self.frames.get(key) }
    /// Apply one plot frame. Err names a frame that cannot be used; the store is then empty, as on the phones.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        self.request_full = None;
        /* i18n-ok: kept in English in the frame; viewer.rs draws it through trs */ let Some(mut o) = decode(bytes) else { self.fail(String::new(), String::new(), "The plot from the hub could not be read. Reopen the view to load it again.", Some(true)); return Err("undecodable plot frame") };
        let key = o.get("key").and_then(C::text).unwrap_or("").to_string();
        let fam = o.get("fam").and_then(C::text).filter(|s| !s.is_empty()).unwrap_or(&key).to_string();
        // a 3D model rides the same socket; the mesh viewer is separate
        if key.starts_with("2|") || key.starts_with("3|") || key.starts_with("4|") { return Ok(()); }
        if let Some(why) = o.get("none").and_then(C::text) {
            self.fail(key, fam, why, o.get("retryable").and_then(C::bool));
            return Ok(());
        }
        let mut refs = match &mut o {
            C::Map(m) => match m.remove("cs") { Some(C::Arr(a)) => a, _ => Vec::new() },
            _ => Vec::new(),
        };
        // `base` names the source this delta is against: held chunks of another source are not what its indexes mean; none named is the last source applied
        let base = o.get("base").and_then(C::text).unwrap_or("");
        let stale_base = (!base.is_empty() && !self.held.contains_key(base))
            || o.get("baseId").and_then(C::text).is_some_and(|id| self.ids.get(base).map(String::as_str) != Some(id));
        let mut sources: Vec<Arc<SavedChunk>> = Vec::with_capacity(refs.len());
        let mut to_cache = Vec::new();
        let mut err: Option<(&'static str, &'static str)> = None;
        {
            let from = if base.is_empty() { self.held_key.as_str() } else { base };
            let held: &[Arc<SavedChunk>] = self.held.get(from).map_or(&[], Vec::as_slice);
            for r in &mut refs {
                match r {
                    C::U(k) if !stale_base && *k >= 0 && (*k as usize) < held.len() => sources.push(held[*k as usize].clone()),
                    C::Text(h) => match saved_by_hash(h) {
                        Some(c) => sources.push(c),
                        /* i18n-ok: kept in English in the frame; viewer.rs draws it through trs */ None => { err = Some(("Invalid geometry reference. Retry to reload this view.", "missing cached chunk hash")); break; }
                    },
                    C::Map(_) => {
                        let ch = Arc::new(SavedChunk::from_wire(r));
                        if let Some(h) = r.get("h").and_then(C::text) { to_cache.push((h, ch.clone())); }
                        sources.push(ch);
                    }
                    /* i18n-ok: kept in English in the frame; viewer.rs draws it through trs */ _ => { err = Some(("Invalid geometry reference. Retry to reload this view.", "invalid geometry reference")); break; }
                }
            }
        }
        if let Some((why, code)) = err {
            let versioned = o.get("plotId").and_then(C::text).is_some();
            self.fail(key.clone(), fam, why, Some(true));
            self.recovering.retain(|k, _| self.frames.contains_key(k));
            if !key.is_empty() && self.recovering.insert(key.clone(), versioned).is_none() {
                self.request_full = Some(key);
            }
            return Err(code);
        }
        // Insert newly decoded chunks AFTER resolving all `C::Text(h)` references in this frame so FIFO eviction
        // can never evict a chunk that appears later in the same frame's `cs` array.
        if !to_cache.is_empty() {
            let mut cache = chunk_cache().lock().unwrap_or_else(|e| e.into_inner());
            for (h, saved) in to_cache { cache.insert(h, saved); }
        }
        let cs = sources.iter().map(|s| s.geometry()).collect();
        let four = |k: &str| -> [f32; 4] { match o.get(k) { Some(C::Arr(a)) if a.len() >= 4 => [0, 1, 2, 3].map(|i| a[i].int().unwrap_or(0) as f32), _ => [0.; 4] } };
        let carried = if base.is_empty() { self.held_key.clone() } else { base.to_owned() };
        self.touch_held(&carried);
        self.recovering.remove(&key);
        self.ids.retain(|k, _| self.held.contains_key(k));
        self.ids.insert(key.clone(), o.get("plotId").and_then(C::text).unwrap_or("").to_string());
        self.held.insert(key.clone(), sources); self.held_key = key.clone();
        let f = Frame { key: key.clone(), fam, bbox: four("box"), chunks: cs, none: String::new(), retryable: None,
            note: o.get("note").and_then(C::text).unwrap_or("").to_string(), warn: o.get("warn").and_then(C::int).unwrap_or(0) != 0 };
        self.retrying.remove(&key);
        self.frame = Some(f.clone()); self.keep(key, f);
        self.bound_held(&carried);
        Ok(())
    }
}


/// Minimum bounding-box area (in `Pick::area` units of 100 µm²) treated as a background copper pour / zone (25 mm², matching `plotview::EDGED`).
pub const ZONE_AREA: u64 = 250_000;

/// Compare two consecutive frames of the same board/schematic (e.g. step `i-1` -> step `i`) using
/// `Arc::ptr_eq` on shared chunks. Returns `(dominant_changed_layer, padded_bbox_um)` for newly
/// added or modified geometry, ignoring full-board zone/plane fills so zone refills never jerk
/// the camera out to the full board while tracing between two parts.
pub fn changed_region(prev: &Frame, next: &Frame, preferred_layers: &[u32]) -> Option<(Option<u32>, [f32; 4])> {
    if prev.chunks.is_empty() || next.chunks.is_empty() { return None }
    let prev_ptrs: std::collections::HashSet<*const Chunk> = prev.chunks.iter().map(Arc::as_ptr).collect();
    let board_w = (next.bbox[2] - next.bbox[0]).abs().max(1.0);
    let board_h = (next.bbox[3] - next.bbox[1]).abs().max(1.0);
    let mut layer_counts: HashMap<u32, usize> = HashMap::new();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut changed_pieces = 0usize;
    for ch in &next.chunks {
        if prev_ptrs.contains(&Arc::as_ptr(ch)) { continue }
        let mut chunk_added = 0usize;
        for p in &ch.pieces {
            if p.bbox[0] > p.bbox[2] || p.bbox[1] > p.bbox[3] { continue }
            let pw = p.bbox[2] - p.bbox[0];
            let ph = p.bbox[3] - p.bbox[1];
            // Skip full-board copper pours / plane refills (fill pieces spanning > 55% of the board)
            // so a zone refill during routing never snaps the camera out to the entire board.
            if p.kind == 0 && (pw > board_w * 0.55 || ph > board_h * 0.55) { continue }
            x0 = x0.min(p.bbox[0]);
            y0 = y0.min(p.bbox[1]);
            x1 = x1.max(p.bbox[2]);
            y1 = y1.max(p.bbox[3]);
            changed_pieces += 1;
            chunk_added += 1;
        }
        if chunk_added > 0 && (preferred_layers.is_empty() || preferred_layers.contains(&ch.layer)) {
            *layer_counts.entry(ch.layer).or_insert(0) += chunk_added;
        }
    }
    if changed_pieces == 0 || x0 > x1 || y0 > y1 { return None }
    let dom_layer = layer_counts.into_iter().max_by_key(|(_, c)| *c).map(|(l, _)| l);
    // Keep at least a 12 mm x 10 mm context window around the changed traces/parts so playback
    // frames the two parts being connected instead of micro-zooming onto a single via.
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let half_w = ((x1 - x0) * 0.65).max(6000.0);
    let half_h = ((y1 - y0) * 0.65).max(5000.0);
    Some((dom_layer, [cx - half_w, cy - half_h, cx + half_w, cy + half_h]))
}

/// A piece a tap lies on: the chunk it is in (its index in the frame, which is the hub's `at`), its info index, its layer and its area (100 square micrometres).
#[derive(Clone, Debug, PartialEq)]
pub struct Pick { pub chunk: usize, pub info: u32, pub layer: u32, pub area: u64, pub kind: u8, pub pts: Vec<f32>, pub r: f32 }
impl Pick {
    /// True when this pick is a large filled region (copper pour / plane zone >= 25 mm²) rather than a trace, via, or small pad.
    pub fn is_zone(&self) -> bool { self.kind == 0 && self.area >= ZONE_AREA }
}

fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay); let l2 = dx * dx + dy * dy;
    let t = if l2 > 0. { (((px - ax) * dx + (py - ay) * dy) / l2).clamp(0., 1.) } else { 0. };
    ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
}
fn inside(pts: &[f32], x: f32, y: f32) -> bool {
    let n = pts.len() / 2; let mut c = false; let mut j = n.wrapping_sub(1);
    for i in 0..n { let (xi, yi, xj, yj) = (pts[2 * i], pts[2 * i + 1], pts[2 * j], pts[2 * j + 1]); if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi { c = !c } j = i; }
    c
}
/// Distance from (x, y) to a piece: 0 inside a fill, to the edge otherwise; to the stroke's centre line less its radius; to a dot less its radius.
fn distance(c: &Chunk, p: &Piece, x: f32, y: f32) -> f32 {
    let start = p.at as usize;
    let Some(end) = (p.n as usize).checked_mul(2).and_then(|len| start.checked_add(len)) else { return f32::MAX };
    let Some(pts) = c.pts.get(start..end) else { return f32::MAX };
    if pts.len() < 2 { return f32::MAX; }
    match p.kind {
        2 => (((x - pts[0]).powi(2) + (y - pts[1]).powi(2)).sqrt() - c.r).max(0.),
        0 => { if inside(pts, x, y) { return 0. } let n = pts.len() / 2; (0..n).map(|i| { let j = (i + 1) % n; seg_dist(x, y, pts[2 * i], pts[2 * i + 1], pts[2 * j], pts[2 * j + 1]) }).fold(f32::MAX, f32::min) }
        _ => (pts.windows(4).step_by(2).map(|w| seg_dist(x, y, w[0], w[1], w[2], w[3])).fold(f32::MAX, f32::min) - c.r).max(0.),
    }
}
/// View.pick / Pick.best: of the pieces within `tol` micrometres of the tap on layers not hidden (`off` mask), traces/pads/vias and small fills
/// always beat background copper pours (`>= ZONE_AREA`), then one the tap is directly on beats one it is only near (a trace clicked beside a part's
/// outline or text is the trace), then the smallest wins, then the one drawn on top.
pub fn hit(f: &Frame, x: f32, y: f32, tol: f32, off: u32) -> Option<Pick> {
    if !x.is_finite() || !y.is_finite() || !tol.is_finite() || tol < 0. { return None; }
    let mut best: Option<(usize, &Piece, u64, (bool, bool, std::cmp::Reverse<u64>, u32))> = None;
    for (ci, c) in f.chunks.iter().enumerate() {
        if c.layer < 32 && (off >> c.layer) & 1 == 1 { continue }
        if c.has_bbox && (x < c.bbox[0] - tol || x > c.bbox[2] + tol || y < c.bbox[1] - tol || y > c.bbox[3] + tol) { continue }
        for p in &c.pieces {
            let b = p.bbox;
            if x < b[0] - tol || x > b[2] + tol || y < b[1] - tol || y > b[3] + tol { continue }
            let area = (((b[2] - b[0]).max(1.) * (b[3] - b[1]).max(1.)) / 100.).min(4e9) as u64;
            let non_zone = !(p.kind == 0 && area >= ZONE_AREA);
            // Upper bound on this piece's rank (even at distance 0): skip expensive geometry checks when already dominated.
            let upper = (non_zone, non_zone, std::cmp::Reverse(area), c.layer);
            if best.as_ref().is_some_and(|(_, _, _, r)| upper < *r) { continue }
            let d = distance(c, p, x, y);
            if d > tol { continue }
            let on = non_zone && d <= tol * 0.25;
            let rank = (non_zone, on, std::cmp::Reverse(area), c.layer);
            if best.as_ref().map_or(true, |(_, _, _, r)| rank >= *r) {
                best = Some((ci, p, area, rank));
            }
        }
    }
    best.and_then(|(ci, p, area, _)| {
        let c = &f.chunks[ci];
        let start = p.at as usize;
        let end = (p.n as usize).checked_mul(2).and_then(|len| start.checked_add(len))?;
        let pts = c.pts.get(start..end)?.to_vec();
        Some(Pick { chunk: ci, info: p.info, layer: c.layer, area, kind: p.kind, pts, r: c.r })
    })
}

/// The versions history.refs lists (the Compare menu): where the repository is, its top folder, and a row (kind, label, commit) for HEAD, the branch point, branches, tags and commits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Refs { pub git: String, pub top: String, pub pcb: String, pub sch: String, pub rows: Vec<(String, String, String)> }
pub fn refs_of(r: &serde_json::Value) -> Option<Refs> {
    let g = |k: &str| r[k].as_str().unwrap_or("").to_string();
    if !r.is_object() { return None }
    let rows = g("refs").lines().filter_map(|l| { let f: Vec<&str> = l.split('\t').collect(); if f.len() < 3 || f[2].is_empty() || !matches!(f[0], "head" | "base" | "branch" | "tag" | "commit" | "turn") { return None } Some((f[0].to_string(), f[1].to_string(), f[2].to_string())) }).take(60).collect();
    Some(Refs { git: g("git"), top: g("top"), pcb: g("pcb"), sch: g("sch"), rows })
}

/// A sheet of the schematic's hierarchy (Hier.show's line: depth, leaf/cycle, name, file; the root is the first row).
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub depth: u32,
    pub leaf: bool,
    pub name: String,
    pub file: String,
    /// Pre-order row index, distinguishing repeated multi-instance uses of the same file.
    pub ordinal: usize,
    /// Bounding box of this sheet symbol on its parent sheet, in micrometres `[x0, y0, x1, y1]`.
    pub bbox_um: Option<[f32; 4]>,
}

fn norm_root(root: &str) -> String {
    root.replace('\\', "/").trim_end_matches('/').to_string()
}

pub fn is_abs_sheet_path(p: &str) -> bool {
    let s = p.replace('\\', "/");
    s.starts_with('/') || (s.len() >= 3 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' && s.as_bytes()[2] == b'/')
}

/// Normalize a sheet path cleanly (converting `\` to `/`, resolving `.` and `..` without escaping root prefix).
pub fn clean_sheet_path(raw: &str) -> Option<String> {
    let norm = raw.trim().replace('\\', "/");
    if norm.is_empty() || norm.contains('\0') { return None; }
    let (prefix, rest) = if let Some(r) = norm.strip_prefix("//") { ("//", r) }
        else if let Some(r) = norm.strip_prefix('/') { ("/", r) }
        else if norm.len() >= 3 && norm.as_bytes()[0].is_ascii_alphabetic() && norm.as_bytes()[1] == b':' && norm.as_bytes()[2] == b'/' { (&norm[..3], &norm[3..]) }
        else { ("", norm.as_str()) };
    let mut stack: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => { stack.pop()?; }
            s => stack.push(s),
        }
    }
    if stack.is_empty() { return None; }
    Some(format!("{prefix}{}", stack.join("/")))
}

/// Resolve a sheet path (absolute, or relative to `current_file` / `root`) and verify it stays inside `root` when `root` is non-empty.
pub fn resolve_card_sheet_path(raw_file: &str, current_file: &str, root: &str) -> Option<String> {
    let trimmed = raw_file.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed.contains('\0') { return None; }
    let joined = if is_abs_sheet_path(&trimmed) {
        trimmed
    } else {
        let abs_cur = if current_file.is_empty() {
            String::new()
        } else if is_abs_sheet_path(current_file) || root.is_empty() {
            current_file.replace('\\', "/")
        } else {
            format!("{}/{}", norm_root(root), current_file.replace('\\', "/").trim_start_matches('/'))
        };
        let base_dir = abs_cur.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        if !base_dir.is_empty() {
            format!("{base_dir}/{trimmed}")
        } else if !root.is_empty() {
            format!("{}/{}", norm_root(root), trimmed.trim_start_matches('/'))
        } else {
            trimmed
        }
    };
    let cleaned = clean_sheet_path(&joined)?;
    if !root.is_empty() {
        let r = norm_root(root);
        if cleaned != r && !cleaned.starts_with(&format!("{r}/")) {
            return None;
        }
    }
    Some(cleaned)
}

/// Whether `sheet_file` refers to the same file as `path` (normalized against `root` if relative).
pub fn sheet_path_matches(sheet_file: &str, path: &str, root: &str) -> bool {
    if sheet_file.is_empty() || path.is_empty() { return false; }
    let a = clean_sheet_path(sheet_file).unwrap_or_else(|| sheet_file.replace('\\', "/"));
    let b_raw = if is_abs_sheet_path(path) || root.is_empty() {
        path.replace('\\', "/")
    } else {
        format!("{}/{}", norm_root(root), path.replace('\\', "/").trim_start_matches('/'))
    };
    let b = clean_sheet_path(&b_raw).unwrap_or(b_raw);
    a == b || a == path.replace('\\', "/")
}

/// `file<TAB>ref<TAB>ref...` per line: the references placed on each sheet file.
pub fn sheet_refs(text: &str) -> Vec<(String, Vec<String>)> {
    text.lines().filter_map(|l| { let mut f = l.split('\t'); let file = f.next()?.to_string(); if file.is_empty() { return None } Some((file, f.map(str::to_string).collect())) }).collect()
}
/// The sheet a reference is placed on, when it is not the one on show (`key` the schematic's source): its row in `sheets` (0.14's Probe.note).
pub fn sheet_of(sheets: &[Sheet], refs: &[(String, Vec<String>)], key: &str, r: &str) -> Option<usize> {
    if r.is_empty() || sheets.len() < 2 { return None }
    let (file, _) = refs.iter().find(|(_, rs)| rs.iter().any(|x| x == r))?;
    let i = sheets.iter().position(|s| sheet_path_matches(&s.file, file, ""))?;
    let mut it = key.splitn(3, '|');
    let (_kind, root, path) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
    let shown = if i == 0 { path.is_empty() || sheet_path_matches(&sheets[i].file, path, root) } else { sheet_path_matches(&sheets[i].file, path, root) };
    if shown { None } else { Some(i) }
}
fn parse_box_um(s: &str) -> Option<[f32; 4]> {
    let mut it = s.split_whitespace().filter_map(|t| t.parse::<f32>().ok());
    let (x0, y0, x1, y1) = (it.next()?, it.next()?, it.next()?, it.next()?);
    if it.next().is_some() || ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) { return None; }
    Some([x0.min(x1) * 1000.0, y0.min(y1) * 1000.0, x0.max(x1) * 1000.0, y0.max(y1) * 1000.0])
}
/// Parse pre-order `rows` (`depth<TAB>cycle<TAB>name<TAB>file`) and per-parent `boxes` (`parent<TAB>x0 y0 x1 y1...` in mm).
pub fn sheet_rows_with_boxes(text: &str, boxes: &str) -> Vec<Sheet> {
    let mut rect_map: HashMap<String, Vec<String>> = HashMap::new();
    for line in boxes.lines() {
        if line.is_empty() { continue; }
        let mut fields = line.split('\t');
        let Some(parent) = fields.next().filter(|s| !s.is_empty()) else { continue };
        let vals: Vec<String> = fields.map(str::to_string).collect();
        if let Some(clean) = clean_sheet_path(parent) {
            if clean != parent { rect_map.insert(clean, vals.clone()); }
        }
        rect_map.insert(parent.to_string(), vals);
    }
    let mut out = Vec::new();
    let mut stack: Vec<(String, usize)> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 4 { continue; }
        let Ok(depth) = f[0].parse::<usize>() else { continue };
        if depth > stack.len() { continue; }
        stack.truncate(depth);
        let raw_file = f[3];
        let file = clean_sheet_path(raw_file).unwrap_or_else(|| raw_file.replace('\\', "/"));
        let bbox_um = if depth > 0 {
            let (parent_file, next_idx) = &mut stack[depth - 1];
            let b = rect_map.get(parent_file.as_str())
                .or_else(|| clean_sheet_path(parent_file).and_then(|c| rect_map.get(&c)))
                .and_then(|cells| cells.get(*next_idx))
                .and_then(|s| parse_box_um(s));
            *next_idx += 1;
            b
        } else {
            None
        };
        let ordinal = out.len();
        stack.push((raw_file.to_string(), 0));
        out.push(Sheet { depth: depth as u32, leaf: f[1] == "1", name: f[2].to_string(), file, ordinal, bbox_um });
    }
    out
}
#[allow(dead_code)]
pub fn sheet_rows(text: &str) -> Vec<Sheet> { sheet_rows_with_boxes(text, "") }

/// An inspected piece's card (Insp.card): its kind, then key = value rows. `g=` (a schematic item's connected group) is cross-probing's business, no row.
#[derive(Clone, Debug, Default, PartialEq)]
/// `g` and `src` are no rows: the item's group and the source it was picked on (set by the cross-probe and kept with the hub's probe as "g=<src>\u{1}<g>",
/// so a page opened later lights it too; the phones read no `g=`).
pub struct Card { pub title: String, pub rows: Vec<(String, String)>, pub g: String, pub src: String }
pub fn card(info: &str) -> Option<Card> {
    if info.trim().is_empty() { return None }
    let mut parts = info.split(';');
    let title = parts.next().unwrap_or("").to_string();
    let (mut g, mut src) = (String::new(), String::new());
    let rows = parts.filter(|p| if let Some(v) = p.strip_prefix("g=") { match v.split_once('\u{1}') { Some((a, b)) => { src = a.to_string(); g = b.to_string() } None => g = v.to_string() } false } else { true })
        .map(|p| match p.split_once('=') { Some((k, v)) => (k.to_string(), v.to_string()), None => (p.to_string(), String::new()) }).collect();
    Some(Card { title, rows, g, src })
}

/// The view: where the plot's centre sits and how many pixels a micrometre is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View { pub cx: f32, pub cy: f32, pub scale: f32 }

impl View {
    /// Fit the box (micrometres) into a viewport of w x h pixels with a margin.
    pub fn fit(bbox: [f32; 4], w: f32, h: f32) -> View {
        let (bw, bh) = ((bbox[2] - bbox[0]).max(1.), (bbox[3] - bbox[1]).max(1.));
        let scale = ((w * 0.94) / bw).min((h * 0.94) / bh);
        View { cx: (bbox[0] + bbox[2]) / 2., cy: (bbox[1] + bbox[3]) / 2., scale: if scale.is_finite() && scale > 0. { scale } else { 1e-3 } }
    }
    /// Plot micrometres to viewport pixels (y down, as the board's y does), using f64 subtraction for deep-zoom precision.
    pub fn to_px(&self, x: f32, y: f32, w: f32, h: f32) -> (f32, f32) {
        (
            (w as f64 * 0.5 + (x as f64 - self.cx as f64) * self.scale as f64) as f32,
            (h as f64 * 0.5 + (y as f64 - self.cy as f64) * self.scale as f64) as f32,
        )
    }
    pub fn to_plot(&self, px: f32, py: f32, w: f32, h: f32) -> (f32, f32) {
        (
            (self.cx as f64 + (px as f64 - w as f64 * 0.5) / self.scale as f64) as f32,
            (self.cy as f64 + (py as f64 - h as f64 * 0.5) / self.scale as f64) as f32,
        )
    }
    /// Deep-zoom ceiling: allows inspecting fine-pitch pads/vias/silkscreen up to 200x fit or 2.0 px/um (2000 px/mm).
    pub fn max_scale(fitted: f32) -> f32 { (fitted * 200.).max(2.0) }
    /// Zoom by `factor` keeping the plot point under the pointer fixed; bounded to 1/60 .. max(200x fitted, 2.0 px/um).
    pub fn zoom(&self, factor: f32, px: f32, py: f32, w: f32, h: f32, fitted: f32) -> View {
        if !factor.is_finite() || factor <= 0. || !self.scale.is_finite() || self.scale <= 0. || !fitted.is_finite() || fitted <= 0. || !px.is_finite() || !py.is_finite() || !w.is_finite() || !h.is_finite() {
            return *self;
        }
        let lo = fitted / 60.;
        let hi = Self::max_scale(fitted);
        if !lo.is_finite() || !hi.is_finite() || lo > hi { return *self; }
        let scale = (self.scale * factor).clamp(lo, hi);
        let (x, y) = self.to_plot(px, py, w, h);
        View {
            cx: (x as f64 - (px as f64 - w as f64 * 0.5) / scale as f64) as f32,
            cy: (y as f64 - (py as f64 - h as f64 * 0.5) / scale as f64) as f32,
            scale,
        }
    }
    pub fn pan(&self, dx: f32, dy: f32) -> View {
        if !dx.is_finite() || !dy.is_finite() || !self.scale.is_finite() || self.scale <= 0. { return *self; }
        View { cx: self.cx - dx / self.scale, cy: self.cy - dy / self.scale, scale: self.scale }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn head(o: &mut Vec<u8>, major: u8, n: usize) { let m = major << 5; if n < 24 { o.push(m | n as u8) } else if n < 256 { o.extend([m | 24, n as u8]) } else if n < 65536 { o.push(m | 25); o.extend((n as u16).to_be_bytes()) } else { o.push(m | 26); o.extend((n as u32).to_be_bytes()) } }
    fn text(o: &mut Vec<u8>, s: &str) { head(o, 3, s.len()); o.extend(s.as_bytes()) }
    fn varint(o: &mut Vec<u8>, mut n: u32) { loop { let b = (n & 127) as u8; n >>= 7; if n == 0 { o.push(b); break } o.push(b | 128) } }
    fn signed(o: &mut Vec<u8>, v: i32) { varint(o, ((v << 1) ^ (v >> 31)) as u32) }
    /// A chunk map {l, c, a, m, w, d} with one piece of points (absolute, written as deltas).
    fn chunk(l: u32, c: u32, m: u32, w: u32, pts: &[(i32, i32)]) -> Vec<u8> {
        let mut d = Vec::new();
        varint(&mut d, 7);                       // info
        if m != 2 { varint(&mut d, pts.len() as u32); }
        let (mut px, mut py) = (0, 0);
        for (x, y) in pts { signed(&mut d, x - px); signed(&mut d, y - py); px = *x; py = *y; }
        let mut o = Vec::new(); head(&mut o, 5, 6);
        for (k, v) in [("l", l), ("c", c), ("a", 255), ("m", m), ("w", w)] { text(&mut o, k); head(&mut o, 0, v as usize); }
        text(&mut o, "d"); head(&mut o, 2, d.len()); o.extend(d); o
    }
    fn frame(key: &str, cs: &[Vec<u8>], refs: &[Option<usize>], bbox: [u32; 4]) -> Vec<u8> {
        let mut o = Vec::new(); head(&mut o, 5, 5);
        o.extend([1]); text(&mut o, "plot"); o.extend([0x18, 31]); text(&mut o, key);
        text(&mut o, "cs"); head(&mut o, 4, refs.len());
        let mut next = 0; for r in refs { match r { Some(k) => head(&mut o, 0, *k), None => { o.extend(&cs[next]); next += 1; } } }
        text(&mut o, "box"); head(&mut o, 4, 4); for v in bbox { head(&mut o, 0, v as usize); }
        text(&mut o, "thick"); head(&mut o, 0, 1600); o
    }
    #[test] fn a_plot_frame_is_recognised_and_its_chunks_decode() {
        let f = frame("0|/p|", &[chunk(3, 0xFF0000, 1, 200, &[(0, 0), (1000, 0), (1000, 500)]), chunk(5, 0x00FF00, 0, 0, &[(0, 0), (100, 0), (100, 100), (0, 100)])], &[None, None], [0, 0, 2000, 1000]);
        assert!(is_plot(&f));
        let mut s = Store::default(); s.receive(&f).unwrap();
        let fr = s.frame.as_ref().unwrap();
        assert_eq!(fr.key, "0|/p|"); assert_eq!(fr.bbox, [0., 0., 2000., 1000.]); assert_eq!(fr.chunks.len(), 2);
        assert_eq!(fr.chunks[0].caps, vec![0., 0., 1000., 0., 100., 1000., 0., 1000., 500., 100.]);   // two capsules, r = w/2
        assert_eq!((fr.chunks[0].layer, fr.chunks[0].color), (3, 0xFF0000));
        assert_eq!(fr.chunks[1].tris.len(), 12); assert_eq!(fr.chunks[1].polys.len(), 1);          // a square: two triangles
    }
    #[test] fn schematic_strokes_keep_file_colors_or_follow_the_theme() {
        use crate::viewers::ae_theme::{chunk_color, palette};
        for (layer, rgb) in [(4, 0xff8000), (5, 0x0000ff)] {
            let mut map = BTreeMap::from([
                ("l".into(), C::U(layer)), ("c".into(), C::U(rgb)), ("a".into(), C::U(128)),
                ("m".into(), C::U(1)), ("w".into(), C::U(200)),
            ]);
            let auto = Chunk::decode(&C::Map(map.clone()));
            map.insert("own".into(), C::U(1));
            let custom = SavedChunk::from_wire(&mut C::Map(map)).geometry();
            assert_eq!(custom.r, 100.);
            for light in [false, true] {
                let color = |c: &Chunk| chunk_color(light, "1|sheet", c.layer, c.color, c.alpha, c.own, 1.);
                let mut file = gpui::rgb(rgb as u32);
                file.a = 128. / 255.;
                assert_eq!(color(&custom), gpui::Hsla::from(file));
                let (hex, alpha) = palette(light).sch[layer as usize];
                let mut theme = gpui::rgb(hex);
                theme.a = alpha;
                assert_eq!(color(&auto), gpui::Hsla::from(theme));
            }
        }
    }
    #[test] fn a_bad_reference_empties_the_store_and_says_so() {
        let mut s = Store::default();
        let f = frame("0|/p|", &[], &[Some(4)], [0, 0, 1, 1]);
        assert!(s.receive(&f).is_err()); assert!(s.frame.as_ref().unwrap().none.contains("Invalid geometry"));
    }
    #[test] fn malformed_frames_are_refused_not_panicked() {
        for bad in [&[0xA1u8][..], &[0xA1, 1, 0x64, b'p'][..], &[0xFF; 40][..], &[][..]] { let mut s = Store::default(); assert!(s.receive(bad).is_err()); }
        let mut d = Vec::new(); head(&mut d, 5, 2); text(&mut d, "cs"); head(&mut d, 4, 1); head(&mut d, 5, 1); text(&mut d, "d"); head(&mut d, 2, 3); d.extend([0x80, 0x80, 0x80]);  // a varint that never ends
        text(&mut d, "key"); text(&mut d, "0|x|");
        let mut s = Store::default(); let _ = s.receive(&d);   // must not panic
    }
    /// The child's `.plot` text for a real project (ecc83's board, microwave): geometry made by the real generator, not by this file's encoder.
    fn child_chunks(text: &str) -> (Vec<u32>, Vec<C>) {
        // the child's lines are not text lines: a chunk's bytes (chars 0..255) may hold newlines, so read by the declared lengths
        let cs: Vec<char> = text.chars().collect();
        let (mut at, mut cks, mut b) = (0usize, Vec::new(), Vec::new());
        while at < cs.len() {
            let tag = cs[at]; at += 1;
            let (mut nums, mut cur) = (Vec::new(), 0u32);
            loop {
                if at >= cs.len() { return (b, cks); }
                let c = cs[at]; at += 1;
                if c == ' ' { nums.push(cur); cur = 0; if tag == 'c' && nums.len() == 8 { break } }
                else if c == '\n' { if tag == 'b' { nums.push(cur) } break }
                else if c.is_ascii_digit() { cur = cur * 10 + (c as u32 - 48) }
            }
            if tag == 'b' { b = nums.clone(); }
            if tag == 'c' && nums.len() == 8 {
                let (dl, il) = (nums[6] as usize, nums[7] as usize);
                let d: Vec<u8> = cs[at..at + dl].iter().map(|c| *c as u32 as u8).collect();
                at += dl + il; if cs.get(at) == Some(&'\n') { at += 1 }
                let mut m = BTreeMap::new();
                for (k, i) in [("s", 0), ("l", 1), ("c", 2), ("a", 3), ("m", 4), ("w", 5)] { m.insert(k.to_string(), C::U(nums[i] as i64)); }
                m.insert("d".into(), C::Bytes(d)); cks.push(C::Map(m));
            }
        }
        (b, cks)
    }
    #[test] fn real_plots_from_the_generator_decode_inside_their_box() {
        for (name, text) in [("ecc83-pp", include_str!("../../../../test/files/fixtures/plot/ecc83-pp.kicad_pcb.plot")), ("microwave", include_str!("../../../../test/files/fixtures/plot/microwave.kicad_pcb.plot"))] {
            let (b, cs) = child_chunks(text);
            assert!(b.len() >= 4 && !cs.is_empty(), "{name}: parsed {} chunks", cs.len());
            let (x0, y0, x1, y1) = (b[0] as f32, b[1] as f32, b[2] as f32, b[3] as f32);
            let (mut caps, mut polys) = (0, 0);
            for c in &cs {
                let ch = Chunk::decode(c);
                caps += ch.caps.len() / 5; polys += ch.polys.len();
                let pad = 200_000.;   // a track's width and a little more
                for s in ch.caps.chunks_exact(5) { for (x, y) in [(s[0], s[1]), (s[2], s[3])] { assert!(x >= x0 - pad && x <= x1 + pad && y >= y0 - pad && y <= y1 + pad, "{name}: ({x},{y}) outside {b:?}"); } }
                for p in &ch.polys { for q in p.chunks_exact(2) { assert!(q[0] >= x0 - pad && q[0] <= x1 + pad && q[1] >= y0 - pad && q[1] <= y1 + pad, "{name}: polygon point outside"); } }
            }
            assert!(caps > 10 && polys > 0, "{name}: {caps} capsules, {polys} polygons");
        }
    }
    /// The first frame the Rust hub sends after kicad.watch for the ecc83 demo (written by the hub's own plot::frame, test/files/fixtures/plot).
    const BOARD: &[u8] = include_bytes!("../../../../test/files/fixtures/plot/ecc83-board.frame.cbor");
    const SCH: &[u8] = include_bytes!("../../../../test/files/fixtures/plot/ecc83-sch.frame.cbor");
    #[test] fn the_hubs_own_board_and_schematic_frames_decode() {
        for (name, bytes, key) in [("board", BOARD, "0|/fixture/ecc83|"), ("schematic", SCH, "1|/fixture/ecc83|")] {
            assert!(is_plot(bytes), "{name}: not recognised as a plot frame");
            let mut s = Store::default(); s.receive(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            let f = s.frame.as_ref().unwrap();
            assert_eq!(f.key, key, "{name}"); assert!(f.none.is_empty()); assert!(f.chunks.len() > 5, "{name}: {} chunks", f.chunks.len());
            assert!(f.bbox[2] > f.bbox[0] && f.bbox[3] > f.bbox[1], "{name}: box {:?}", f.bbox);
            let (mut caps, mut polys) = (0, 0);
            for c in &f.chunks { caps += c.caps.len() / 5; polys += c.polys.len(); assert!(c.alpha > 0. && c.alpha <= 1.); }
            assert!(caps > 10, "{name}: {caps} capsules"); if name == "board" { assert!(polys > 0, "no filled shapes on a board"); }
            // every capsule end sits inside the box (a margin for a track's width)
            let pad = 300_000.;
            for c in &f.chunks { for sgm in c.caps.chunks_exact(5) { for (x, y) in [(sgm[0], sgm[1]), (sgm[2], sgm[3])] { assert!(x >= f.bbox[0] - pad && x <= f.bbox[2] + pad && y >= f.bbox[1] - pad && y <= f.bbox[3] + pad, "{name}: ({x},{y}) outside {:?}", f.bbox); } } }
            let v = View::fit(f.bbox, 480., 600.); assert!(v.scale > 0. && v.scale.is_finite());
        }
    }
    #[test] fn a_delta_against_another_source_is_refused() {
        let a = frame("0|/p|", &[chunk(1, 1, 1, 10, &[(0, 0), (5, 5)])], &[None], [0, 0, 10, 10]);
        let mut s = Store::default(); s.receive(&a).unwrap();
        // a frame naming a different base that keeps chunk 0 by index
        let mut o = Vec::new(); head(&mut o, 5, 4); o.extend([1]); text(&mut o, "plot"); o.extend([0x18, 31]); text(&mut o, "1|/q|"); text(&mut o, "base"); text(&mut o, "0|/other|"); text(&mut o, "cs"); head(&mut o, 4, 1); head(&mut o, 0, 0);
        assert!(s.receive(&o).is_err()); assert!(s.frame.as_ref().unwrap().none.contains("Invalid geometry"));
    }
    #[test] fn fit_centres_the_box_and_zoom_keeps_the_point_under_the_pointer() {
        let v = View::fit([0., 0., 2000., 1000.], 940., 500.);
        assert!((v.cx - 1000.).abs() < 1e-3 && (v.cy - 500.).abs() < 1e-3); assert!((v.scale - 0.4418).abs() < 1e-3, "{}", v.scale);
        let (x, y) = v.to_plot(100., 80., 940., 500.);
        let z = v.zoom(2., 100., 80., 940., 500., v.scale);
        let (x2, y2) = z.to_plot(100., 80., 940., 500.);
        assert!((x - x2).abs() < 1e-2 && (y - y2).abs() < 1e-2);
        assert!(v.zoom(1e9, 0., 0., 940., 500., v.scale).scale <= View::max_scale(v.scale) * 1.001); assert!(v.zoom(1e-9, 0., 0., 940., 500., v.scale).scale >= v.scale / 60.001);
        let p = v.pan(10., 0.); assert!(p.cx < v.cx);
    }

    #[test] fn a_tap_picks_the_smallest_piece_then_the_top_layer_and_skips_hidden_layers() {
        let mk = |layer: u32, kind: u8, pts: &[f32], info: u32| Chunk { layer, r: 50., pieces: vec![Piece { info, bbox: { let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN]; for q in pts.chunks(2) { b = [b[0].min(q[0]), b[1].min(q[1]), b[2].max(q[0]), b[3].max(q[1])]; } [b[0] - 50., b[1] - 50., b[2] + 50., b[3] + 50.] }, at: 0, n: (pts.len() / 2) as u32, kind }], pts: pts.to_vec(), ..Default::default() };
        let zone = mk(5, 0, &[0., 0., 10000., 0., 10000., 10000., 0., 10000.], 1);
        let pad = mk(12, 2, &[5000., 5000.], 2);
        let f = Frame { chunks: vec![Arc::new(zone), Arc::new(pad)], ..Default::default() };
        assert_eq!(hit(&f, 5000., 5000., 100., 0).map(|p| (p.chunk, p.info)), Some((1, 2)), "the pad, not the zone it sits in");
        assert_eq!(hit(&f, 5000., 5000., 100., 1 << 12).map(|p| p.info), Some(1), "a hidden layer is not there to tap");
        assert_eq!(hit(&f, 9000., 9000., 100., 0).map(|p| p.info), Some(1));
        assert!(hit(&f, 20000., 20000., 100., 0).is_none());
        let line = mk(3, 1, &[0., 0., 1000., 0.], 7); let g = Frame { chunks: vec![Arc::new(line)], ..Default::default() };
        assert_eq!(hit(&g, 500., 120., 100., 0).map(|p| p.info), Some(7), "within the stroke's width and the finger's reach"); assert!(hit(&g, 500., 500., 100., 0).is_none());
        // a long trace tapped on, beside a small text just within reach: the trace (the text's box is smaller, but the tap is not on it)
        let (trace, text) = (mk(5, 1, &[0., 0., 10000., 0.], 8), mk(16, 1, &[5000., 140., 5300., 140.], 9));
        let h = Frame { chunks: vec![Arc::new(trace), Arc::new(text)], ..Default::default() };
        assert_eq!(hit(&h, 5100., 10., 100., 0).map(|p| p.info), Some(8)); assert_eq!(hit(&h, 5100., 130., 100., 0).map(|p| p.info), Some(9), "on the text: the text");
        // near-click next to a trace sitting over a full-board copper pour: the trace must win over the zone (even when d > tol * 0.25)
        let gnd = mk(5, 0, &[0., 0., 20000., 0., 20000., 20000., 0., 20000.], 10);
        let sig = mk(12, 1, &[1000., 5000., 9000., 5000.], 11);
        let board = Frame { chunks: vec![Arc::new(gnd), Arc::new(sig)], ..Default::default() };
        let near = hit(&board, 5000., 5120., 100., 0).expect("trace within tolerance");
        assert_eq!(near.info, 11, "a trace within tap tolerance beats the underlying copper pour");
        assert!(!near.is_zone());
        let empty_pour = hit(&board, 15000., 15000., 100., 0).expect("open copper pour");
        assert_eq!(empty_pour.info, 10);
        assert!(empty_pour.is_zone(), "copper pour >= 25 mm^2 is classified as a zone");
    }

    #[test]
    fn inactive_sources_and_frames_evict_in_usage_order() {
        let mut store = Store::default();
        for key in ["a","b","c"] {
            store.held.insert(key.into(), vec![Arc::new(SavedChunk {
                live: Default::default(), header: Header::read(&C::U(0)),
                data: vec![0; COLD_SOURCE_BYTES / 3].into(),
            })]);
            store.touch_held(key);
        }
        store.touch_held("a");
        store.bound_held("");
        assert!(store.held.contains_key("a") && store.held.contains_key("c"));
        assert!(!store.held.contains_key("b"));
        let large = Arc::new(Chunk { caps: Vec::with_capacity(INACTIVE_FRAME_BYTES / 4 + 1), ..Default::default() });
        for key in ["a","b","c"] {
            store.keep(key.into(), Frame { key: key.into(), chunks: vec![large.clone()], ..Default::default() });
        }
        assert!(store.frame_for("a").is_none());
        assert_eq!(store.hot.len(), 2);
    }

    #[test]
    fn dropped_sheet_update_rejects_an_in_range_index_and_recovers_once() {
        let mut store = Store::default();
        let sheet = "1|/p|sheet";
        let mut full = frame(sheet, &[chunk(3, 0, 1, 20, &[(0,0), (1,1)])], &[None], [0;4]);
        full[0] += 1; text(&mut full, "plotId"); text(&mut full, "first");
        store.receive(&full).unwrap();
        store.receive(&frame("0|/p|", &[], &[], [0;4])).unwrap();
        let mut delta = frame(sheet, &[], &[Some(0)], [0;4]);
        delta[0] += 3;
        for (k, v) in [("base",sheet), ("baseId","dropped"), ("plotId","third")] {
            text(&mut delta, k); text(&mut delta, v);
        }
        for first in [true, false] {
            assert!(store.receive(&delta).is_err());
            assert_eq!(store.take_recovery().as_deref(), first.then_some(sheet));
            assert!(store.can_resync(sheet));
            assert_eq!(store.frame_for(sheet).unwrap().retryable, Some(true));
        }
        store.receive(&full).unwrap();
        assert!(!store.can_resync(sheet));
        assert_eq!(store.frame_for(sheet).unwrap().chunks.len(), 1);
    }

    static HASH_TEST: Mutex<()> = Mutex::new(());

    #[test]
    fn cached_chunk_refs_are_not_self_evicted_mid_frame() {
        let _guard = HASH_TEST.lock().unwrap();
        // Fill cache to capacity with an oldest target chunk at the head of FIFO order, then receive a single frame
        // that contains >1 new full chunk BEFORE referencing the oldest cached hash: deferred insertion must keep
        // the oldest hash resolvable during the frame instead of failing with "Invalid geometry reference".
        let cache_chunk = |hash: &str, chunk: &Arc<Chunk>| {
            let raw = C::Map(BTreeMap::from([("l".into(), C::U(chunk.layer.into()))]));
            cache_decoded(hash, chunk, &raw);
        };
        let target_hash = "0000000000000001";
        cache_chunk(target_hash, &Arc::new(Chunk { layer: 1, ..Default::default() }));
        for i in 2..=(MAX_CHUNK_CACHE + 2) {
            let h = format!("{i:016x}");
            cache_chunk(&h, &Arc::new(Chunk { layer: 1, ..Default::default() }));
        }
        // Re-insert target_hash so it sits at the tail, then fill MAX_CHUNK_CACHE - 1 more so it sits at the head of eviction.
        let head_hash = "fedcba9876543210";
        cache_chunk(head_hash, &Arc::new(Chunk { layer: 2, ..Default::default() }));
        for i in 1..MAX_CHUNK_CACHE {
            let h = format!("a{:015x}", i);
            cache_chunk(&h, &Arc::new(Chunk { layer: 1, ..Default::default() }));
        }
        assert!(get_cached_chunk(head_hash).is_some(), "head_hash must be at front of FIFO");
        // Build a frame with 4 new hashed chunks BEFORE a `C::Text(head_hash)` reference
        let mut o = Vec::new();
        head(&mut o, 5, 4);
        o.extend([1]); text(&mut o, "plot");
        o.extend([0x18, 31]); text(&mut o, "0|/p|");
        text(&mut o, "box"); head(&mut o, 4, 4); for v in [0usize, 0, 10, 10] { head(&mut o, 0, v); }
        text(&mut o, "cs"); head(&mut o, 4, 5);
        for i in 0..4u64 {
            head(&mut o, 5, 7);
            text(&mut o, "l"); head(&mut o, 0, 1);
            text(&mut o, "c"); head(&mut o, 0, 1);
            text(&mut o, "a"); head(&mut o, 0, 255);
            text(&mut o, "m"); head(&mut o, 0, 1);
            text(&mut o, "w"); head(&mut o, 0, 10);
            text(&mut o, "d"); head(&mut o, 2, 0);
            text(&mut o, "h"); text(&mut o, &format!("b{:015x}", i));
        }
        text(&mut o, head_hash);
        let mut s = Store::default();
        assert!(s.receive(&o).is_ok(), "deferred cache insertion must not self-evict head_hash mid-frame");
        assert_eq!(s.frame.as_ref().unwrap().chunks.len(), 5);
        let first = &s.frame.as_ref().unwrap().chunks[4];
        let weak = Arc::downgrade(first);
        let original = Chunk { layer: 2, alpha: 1., ..Default::default() };
        s.retain_keys(&["0|/q|".into()]);
        assert!(weak.upgrade().is_some(), "keep the last drawing across a board switch");
        s.retain_keys(&[]);
        assert!(weak.upgrade().is_none());
        // The old base remains addressable by index after its visible frame is gone.
        let mut delta = Vec::new();
        head(&mut delta, 5, 3);
        text(&mut delta, "key"); text(&mut delta, "0|/q|");
        text(&mut delta, "base"); text(&mut delta, "0|/p|");
        text(&mut delta, "cs"); head(&mut delta, 4, 1); head(&mut delta, 0, 4);
        s.receive(&delta).unwrap();
        assert_eq!(*s.frame.as_ref().unwrap().chunks[0], original);
    }
    #[test] fn ccw_teardrop_at_large_board_coords_normalizes_to_positive_winding() {
        // Concave curved teardrop at 150,000 um offset in CCW winding (negative signed area in Y-down).
        // Naive f32 shoelace without origin shift loses precision here; shifted f64 must normalize it to > 0.
        let mut poly = vec![
            150_000.0f32, 100_100.0,
            150_300.0, 100_120.0,
            150_600.0, 100_220.0,
            150_850.0, 100_450.0,
            151_200.0, 100_000.0,
            150_850.0, 99_550.0,
            150_600.0, 99_780.0,
            150_300.0, 99_880.0,
            150_000.0, 99_900.0,
        ];
        // Reverse to guarantee CCW input
        if poly_signed_area2(&poly) > 0.0 {
            let n = poly.len() / 2;
            for k in 0..n / 2 {
                let j = n - 1 - k;
                poly.swap(2 * k, 2 * j);
                poly.swap(2 * k + 1, 2 * j + 1);
            }
        }
        assert!(poly_signed_area2(&poly) < 0.0);
        normalize_poly_winding(&mut poly);
        assert!(poly_signed_area2(&poly) > 0.0, "normalized teardrop must have positive signed area");
    }

    #[test]
    fn truncated_varint_and_non_finite_view_or_hit_never_panic() {
        // Truncated varint mid-point: info=1, n=2, point 0=(10,20), point 1 has dx=5 then truncated dy
        let mut d = Vec::new();
        varint(&mut d, 1);
        varint(&mut d, 2);
        signed(&mut d, 10);
        signed(&mut d, 20);
        signed(&mut d, 5);
        d.push(0x80); // truncated varint for dy
        let mut m = BTreeMap::new();
        for (k, v) in [("l", 1i64), ("c", 1), ("a", 255), ("m", 1), ("w", 10)] { m.insert(k.to_string(), C::U(v)); }
        m.insert("d".into(), C::Bytes(d));
        let ch = Chunk::decode(&C::Map(m));
        assert_eq!(ch.pts, vec![10., 20.], "partial point at EOF must be discarded");

        // Non-finite / non-positive View::zoom and View::pan must preserve state without panicking
        let v = View::fit([0., 0., 2000., 1000.], 940., 500.);
        assert_eq!(v.zoom(f32::NAN, 100., 80., 940., 500., v.scale), v);
        assert_eq!(v.zoom(2., 100., 80., 940., 500., f32::NAN), v);
        assert_eq!(v.zoom(2., 100., 80., 940., 500., 0.), v);
        assert_eq!(v.zoom(-1., 100., 80., 940., 500., v.scale), v);
        assert_eq!(v.pan(f32::NAN, 10.), v);
        assert_eq!(v.pan(10., f32::INFINITY), v);

        // Non-finite hit coordinates / negative tol / out-of-bounds piece slice must not panic
        let bad_chunk = Chunk {
            layer: 1,
            r: 10.,
            pieces: vec![Piece { info: 1, bbox: [0., 0., 100., 100.], at: 99, n: 4, kind: 1 }],
            pts: vec![0., 0.],
            ..Default::default()
        };
        let bad_frame = Frame { chunks: vec![Arc::new(bad_chunk)], ..Default::default() };
        assert!(hit(&bad_frame, 10., 10., 50., 0).is_none());
        assert!(hit(&bad_frame, f32::NAN, 10., 50., 0).is_none());
        assert!(hit(&bad_frame, 10., 10., -1., 0).is_none());
    }

    #[test]
    fn hit_pruning_matches_exhaustive_pick_on_real_board() {
        let mut s = Store::default();
        s.receive(BOARD).unwrap();
        let f = s.frame.as_ref().unwrap();
        let [x0, y0, x1, y1] = f.bbox;
        let tol = 500.;
        // Exhaustive reference without upper-bound pruning
        let naive = |x: f32, y: f32| -> Option<(usize, u32)> {
            let mut best: Option<((usize, u32), (bool, bool, std::cmp::Reverse<u64>, u32))> = None;
            for (ci, c) in f.chunks.iter().enumerate() {
                for p in &c.pieces {
                    let b = p.bbox;
                    if x < b[0] - tol || x > b[2] + tol || y < b[1] - tol || y > b[3] + tol { continue }
                    let d = distance(c, p, x, y);
                    if d > tol { continue }
                    let area = (((b[2] - b[0]).max(1.) * (b[3] - b[1]).max(1.)) / 100.).min(4e9) as u64;
                    let non_zone = !(p.kind == 0 && area >= ZONE_AREA);
                    let on = non_zone && d <= tol * 0.25;
                    let rank = (non_zone, on, std::cmp::Reverse(area), c.layer);
                    if best.as_ref().map_or(true, |(_, r)| rank >= *r) {
                        best = Some(((ci, p.info), rank));
                    }
                }
            }
            best.map(|(id, _)| id)
        };
        let mut hits = 0usize;
        for gy in 0..16 {
            for gx in 0..16 {
                let x = x0 + (x1 - x0) * (gx as f32 + 0.5) / 16.;
                let y = y0 + (y1 - y0) * (gy as f32 + 0.5) / 16.;
                let got = hit(f, x, y, tol, 0).map(|p| (p.chunk, p.info));
                let want = naive(x, y);
                assert_eq!(got, want, "mismatch at ({x}, {y})");
                if got.is_some() { hits += 1; }
            }
        }
        assert!(hits > 10, "expected real board hits across sample grid, got {hits}");
    }

    #[test]
    fn sheets_store_parses_boxes_scopes_roots_tiles_and_gens() {
        let mut s = Store::default();
        let rows_a = "0\t0\tmain.kicad_sch\t/projA/main.kicad_sch\n1\t0\tPower\t/projA/sub/power.kicad_sch\n2\t0\tReg\t/projA/sub/../shared/reg.kicad_sch";
        let boxes_a = "/projA/main.kicad_sch\t10 20 60 50\n/projA/sub/power.kicad_sch\t40 30 15 10";
        s.receive_sheets("/projA".into(), String::new(), 5, rows_a, boxes_a, "/projA/sub/power.kicad_sch\tU1");
        let (sh, refs) = s.sheets_for(None, "1|/projA|");
        assert_eq!(sh.len(), 3);
        assert_eq!(sh[1].bbox_um, Some([10_000., 20_000., 60_000., 50_000.]));
        // Reversed box coordinates are normalized to [min, min, max, max]
        assert_eq!(sh[2].bbox_um, Some([15_000., 10_000., 40_000., 30_000.]));
        assert_eq!(sh[2].file, "/projA/shared/reg.kicad_sch");
        assert_eq!(refs.len(), 1);
        // Stale older gen for same root is ignored
        s.receive_sheets("/projA".into(), String::new(), 3, "0\t0\told\t/projA/old.kicad_sch", "", "");
        assert_eq!(s.sheets_for(None, "1|/projA|").0.len(), 3);
        // Different project root does not inherit /projA's sheets
        assert!(s.sheets_for(None, "1|/projB|").0.is_empty());
        // Unrelated board schematic in same project does not inherit /projA/main's sheets
        assert!(s.sheets_for(None, "1|/projA|/projA/other_board.kicad_sch").0.is_empty());
        // Tile slot is isolated from standalone slot
        s.receive_sheets("/projA".into(), "t2".into(), 1, "0\t0\tb.kicad_sch\t/projA/b.kicad_sch\n1\t0\tSubB\t/projA/sub_b.kicad_sch", "/projA/b.kicad_sch\t5 5 25 25", "");
        assert_eq!(s.sheets_for(Some("t2"), "1|/projA|/projA/b.kicad_sch").0.len(), 2);
        assert_eq!(s.sheets_for(None, "1|/projA|").0.len(), 3);
        // Late frame from another root never overwrites /projA's stored tree
        s.receive_sheets("/projB".into(), String::new(), 1, "0\t0\tb\t/projB/b.kicad_sch", "", "");
        assert_eq!(s.sheets_for(None, "1|/projA|").0.len(), 3);
        assert_eq!(s.sheets_for(None, "1|/projB|").0.len(), 1);
        // Historical and comparison schematic frames disable live sheet navigation
        assert!(s.sheets_for(None, "1|/projA|git\t/projA/.git\tabcdef\t6\t/projA/main.kicad_sch").0.is_empty());
        assert!(s.sheets_for(None, "1|/projA|diff\nold\nnew").0.is_empty());
        // Reconnect resets generation floors so gen=1 from restarted hub is accepted
        s.reset_sheet_gens();
        s.receive_sheets("/projA".into(), String::new(), 1, "0\t0\tnew.kicad_sch\t/projA/new.kicad_sch", "", "");
        assert_eq!(s.sheets_for(None, "1|/projA|").0.len(), 1);
    }
}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
pub(crate) fn exercise_chunk_cache() {
    // Previously visited sources. The active drawing is owned separately by Store.
    for i in 0..128u32 {
        let data = (0..2048u32).flat_map(|n| [((n+i)%127) as u8, 2, 6, 8, (i%63+1) as u8, 5]).collect();
        let mut obj = C::Map(BTreeMap::from([("d".into(), C::Bytes(data)), ("m".into(), C::U(1))]));
        let saved = Arc::new(SavedChunk::from_wire(&mut obj));
        let shown = saved.geometry();
        chunk_cache().lock().unwrap().insert(&format!("{i:016x}"), saved);
        std::hint::black_box(shown);
    }
}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
pub(crate) fn exercise_return() {
    let mut times = Vec::new();
    for i in (96..128u32).rev() {
        let hash = format!("{i:016x}");
        let start = std::time::Instant::now();
        let chunk = get_cached_chunk(&hash).unwrap();
        times.push(start.elapsed().as_nanos());
        std::hint::black_box(&chunk);
    }
    times.sort_unstable();
    eprintln!("PLOT p50_ns={} p95_ns={}", times[15], times[30]); // i18n-ok: counters
}
