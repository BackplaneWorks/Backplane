//! The index of what was said: every message (the person's and the agents', `MessagePosted`) by the words in it, so a search across thousands of
//! threads reads only the messages that hold the words, never the whole log.
//!
//! Two-tier layout for low steady-state RSS (~5 MB instead of ~120+ MB on 100k+ messages):
//! - Compact disk-backed base (`<home>/ckpt/search.bin`): sorted flat term table + LEB128 delta-encoded postings,
//!   queried via `pread` (zero `RssAnon` for the vocabulary/postings; OS page cache keeps hot queries <20 ms).
//! - Small in-RAM delta overlay (`delta_terms`) for messages appended since the last flush; automatically compacted
//!   into `search.bin` once it grows past `FLUSH_DOCS` or `FLUSH_TERMS`, followed by `ckpt::trim_heap()`.
//!
//! A word is found where 0.14's Find found it: anywhere inside what was said, any case. The index maps each token (a run of letters and digits,
//! lower case) to the messages holding it; a query word is looked up in every token containing its own tokens, and the candidates are then read
//! back from the log and checked against the whole text, so the answer is exactly "the text has every word". A message posted again (its text
//! replaced) is found by its newest text only.
use crate::plat::fs::FileExt;
use crate::store::Store;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

/// Tokens longer than this are cut (hashes and base64 would only bloat the vocabulary; a word past the cut is still found when the rest of the query narrows it).
const TOKEN_MAX: usize = 48;
/// Compact the RAM delta overlay into `ckpt/search.bin` once it reaches either threshold.
const FLUSH_DOCS: usize = 2_000;
const FLUSH_TERMS: usize = 4_096;

const MAGIC: &[u8; 8] = b"BPSIDX01";
const FORMAT_VERSION: u64 = 1;
const HEADER_LEN: usize = 80;

#[derive(Clone, Copy)]
struct Doc { thread: u32, line: u32, at: u32, user: bool, live: bool }

const TERM_BLOCK_SIZE: usize = 64;

/// Compact in-memory block directory + trigram-to-block index over `search.bin`'s sorted `terms` section.
/// Avoids O(V) full-vocabulary disk scans on queries of length >= 3 while keeping RSS tiny.
struct TermDir {
    /// `(offset_from_terms_off, byte_len)` for each 64-term block.
    blocks: Vec<(u64, u32)>,
    /// 3-byte trigram -> sorted ascending block indices containing at least one term with that trigram.
    tri_blocks: HashMap<[u8; 3], Vec<u32>>,
}

impl TermDir {
    fn build(file: &File, terms_off: u64, terms_len: u64) -> Self {
        let mut blocks: Vec<(u64, u32)> = Vec::new();
        let mut tri_blocks: HashMap<[u8; 3], Vec<u32>> = HashMap::new();
        if terms_len == 0 {
            return Self { blocks, tri_blocks };
        }
        let mut pos = terms_off;
        let end = terms_off + terms_len;
        let mut buf = vec![0u8; 256 * 1024];
        let mut off = 0usize;
        let mut valid = 0usize;

        let mut block_start = 0u64;
        let mut block_count = 0usize;
        let mut cur_rel = 0u64;
        let mut block_id = 0u32;

        loop {
            if valid - off < 1 {
                let rem = valid - off;
                if rem > 0 && off > 0 { buf.copy_within(off..valid, 0); }
                off = 0; valid = rem;
                let avail = (end - pos) as usize;
                if avail == 0 { break }
                let want = avail.min(buf.len() - valid);
                if file.read_exact_at(&mut buf[valid..valid + want], pos).is_err() { break }
                pos += want as u64; valid += want;
            }
            let tlen = buf[off] as usize;
            let rec_len = 1 + tlen + 12;
            if valid - off < rec_len {
                let rem = valid - off;
                if rem > 0 && off > 0 { buf.copy_within(off..valid, 0); }
                off = 0; valid = rem;
                let avail = (end - pos) as usize;
                if avail == 0 { break }
                let want = avail.min(buf.len() - valid);
                if file.read_exact_at(&mut buf[valid..valid + want], pos).is_err() { break }
                pos += want as u64; valid += want;
                if valid - off < rec_len { break }
            }
            let term = &buf[off + 1..off + 1 + tlen];
            if term.len() >= 3 {
                for w in term.windows(3) {
                    let tri = [w[0], w[1], w[2]];
                    let v = tri_blocks.entry(tri).or_default();
                    if v.last().copied() != Some(block_id) {
                        v.push(block_id);
                    }
                }
            }
            off += rec_len;
            cur_rel += rec_len as u64;
            block_count += 1;
            if block_count >= TERM_BLOCK_SIZE {
                blocks.push((block_start, (cur_rel - block_start) as u32));
                block_start = cur_rel;
                block_count = 0;
                block_id += 1;
            }
        }
        if block_count > 0 && cur_rel > block_start {
            blocks.push((block_start, (cur_rel - block_start) as u32));
        }
        Self { blocks, tri_blocks }
    }

    fn candidate_blocks(&self, needle: &[u8]) -> Option<Vec<u32>> {
        if needle.len() < 3 || self.blocks.is_empty() {
            return None;
        }
        let mut lists: Vec<&[u32]> = Vec::new();
        for w in needle.windows(3) {
            let tri = [w[0], w[1], w[2]];
            match self.tri_blocks.get(&tri) {
                Some(v) => lists.push(v.as_slice()),
                None => return Some(Vec::new()),
            }
        }
        if lists.is_empty() {
            return Some(Vec::new());
        }
        lists.sort_by_key(|l| l.len());
        let mut cur = lists[0].to_vec();
        let mut next = Vec::with_capacity(cur.len());
        for other in &lists[1..] {
            if cur.is_empty() { break }
            next.clear();
            let (mut i, mut j) = (0usize, 0usize);
            while i < cur.len() && j < other.len() {
                match cur[i].cmp(&other[j]) {
                    std::cmp::Ordering::Equal => { next.push(cur[i]); i += 1; j += 1; }
                    std::cmp::Ordering::Less => i += 1,
                    std::cmp::Ordering::Greater => j += 1,
                }
            }
            std::mem::swap(&mut cur, &mut next);
        }
        Some(cur)
    }
}

struct DiskBase {
    file: File,
    #[allow(dead_code)]
    through: usize,
    terms_off: u64,
    terms_len: u64,
    postings_off: u64,
    dir: TermDir,
}

// Keep every bit of the thread number and FNV hash. Splitting the hash
// gives each occupied or empty map bucket a 16-byte stride instead of 24
// on 64-bit targets. The persisted key is still a u32 followed by a u64.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct MessageKey(u32, u32, u32);

impl MessageKey {
    fn new(thread: u32, hash: u64) -> Self {
        Self(thread, hash as u32, (hash >> 32) as u32)
    }
    fn hash64(self) -> u64 { self.1 as u64 | ((self.2 as u64) << 32) }
}

#[test]
fn message_key_preserves_all_hash_bits_without_padding() {
    assert_eq!(std::mem::size_of::<(MessageKey, u32)>(), 16);
    for hash in [0, u64::MAX, 1 << 32, 0xfedc_ba98_7654_3210] {
        assert_eq!(MessageKey::new(123, hash).hash64(), hash);
    }
}

#[derive(Default)]
pub struct Index {
    /// log lines read
    through: usize,
    threads: Vec<Box<str>>, thread_ix: HashMap<Box<str>, u32>,
    docs: Vec<Doc>,
    /// (thread, fnv64(msg)) → its newest doc
    newest: HashMap<MessageKey, u32>,
    /// in-RAM overlay for tokens added since `base` was written (or all tokens before first flush)
    delta_terms: HashMap<Box<str>, Vec<u32>>,
    /// docs added since last flush
    delta_docs: usize,
    /// disk-backed compacted term/postings index (`ckpt/search.bin`)
    base: Option<DiskBase>,
    /// thread → its docs, ascending
    by_thread: Vec<Vec<u32>>,
}

/// Lightweight candidate doc collected under `idx.read()` so `store.get()` disk I/O runs lock-free after dropping the lock.
#[derive(Debug, Clone)]
pub struct CandidateDoc {
    pub thread: String,
    pub line: u32,
    pub at: u32,
    pub user: bool,
}

/// Index the reply's body and its own file chips. For a hit, keep the body alone
/// when it already matches, so its snippet stays the same.
fn reply_text<'a>(user: bool, text: &'a str, words: &[String]) -> Option<Cow<'a, str>> {
    let body = crate::data::reply_body(user, text)?;
    let mut shown = crate::data::shown_text(body);
    let mut files = crate::data::file_chips(body).peekable();
    if files.peek().is_some() && (words.is_empty() || !has_all(&shown.to_lowercase(), words)) {
        let text = shown.to_mut();
        for (name, _) in files {
            if !text.is_empty() { text.push('\n') }
            text.push_str(name);
        }
    }
    Some(shown)
}

/// Older search.bin files also have quote and path tokens. Verify before counting a hit against any cap.
fn said<'a>(v: &'a Value, user: bool, words: &[String]) -> Cow<'a, str> {
    use crate::model::voice_mark;
    let text = v["text"].as_str().unwrap_or("");
    // Dictation wraps the reply itself. Unwrap in the same order as a page (model.rs, then data).
    if user && text.starts_with(voice_mark::OPEN) {
        let (spoken, _) = voice_mark::split(text);
        if let Some(body) = reply_text(user, &spoken, words) { return Cow::Owned(body.into_owned()) }
    }
    reply_text(user, text, words).unwrap_or(Cow::Borrowed(text))
}

/// Verify pre-collected candidates against the log (`store.get`) completely lock-free (no `Index` or `Policy` lock held during disk I/O).
pub fn verify_candidates(
    store: &Store,
    candidates: &[CandidateDoc],
    words: &[String],
    per: Option<usize>,
    limit: usize,
) -> (Vec<Found>, bool) {
    let mut out = Vec::new();
    if words.is_empty() || limit == 0 {
        return (out, false);
    }
    let mut count: HashMap<&str, usize> = HashMap::new();
    for chunk in candidates.chunks(32) {
        let batch: Vec<_> = chunk.iter().filter(|c| !per.is_some_and(|cap| count.get(c.thread.as_str()).copied().unwrap_or(0) >= cap)).collect();
        if batch.is_empty() { continue }
        let idxs: Vec<_> = batch.iter().map(|c| c.line as usize).collect();
        let lines = store.get_many(&idxs).unwrap_or_else(|_| idxs.iter().map(|&i| store.get(i).unwrap_or_default()).collect());
        for (c, line) in batch.into_iter().zip(lines) {
            if per.map_or(false, |cap| count.get(c.thread.as_str()).copied().unwrap_or(0) >= cap) {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            let text = said(&v, c.user, words);
            if !has_all(&text.to_lowercase(), words) { continue }
            if out.len() >= limit { return (out, true) }
            *count.entry(c.thread.as_str()).or_default() += 1;
            out.push(Found {
                thread: c.thread.clone(),
                msg: v["msg"].as_str().unwrap_or("").to_string(),
                role: if c.user { "user" } else { "assistant" }.into(),
                text: text.into_owned(),
                at: c.at as u64,
            });
        }
    }
    (out, false)
}

/// A message found: its thread, the message, who said it, when (unix s), and the text its author wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct Found { pub thread: String, pub msg: String, pub role: String, pub text: String, pub at: u64 }

/// The tokens of a text: runs of letters and digits, lower case, each cut at TOKEN_MAX characters.
pub fn tokens(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(|t| t.chars().flat_map(char::to_lowercase).take(TOKEN_MAX).collect())
}

/// What a query asks of a message: every word in its text, any case.
pub fn has_all(text_lower: &str, words: &[String]) -> bool { words.iter().all(|w| text_lower.contains(w.as_str())) }

fn msg_hash(msg: &str) -> u64 { crate::ckpt::fnv(msg.as_bytes()) }

fn encode_varint(mut v: u32, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn encode_postings(docs: &[u32], out: &mut Vec<u8>) {
    let mut prev = 0u32;
    for &d in docs {
        encode_varint(d.saturating_sub(prev), out);
        prev = d;
    }
}

fn decode_postings_into_bits(bytes: &[u8], bits: &mut [u64]) {
    let mut i = 0usize;
    let mut doc = 0u32;
    let max_docs = bits.len() * 64;
    while i < bytes.len() {
        let mut delta = 0u32;
        let mut shift = 0u32;
        loop {
            if i >= bytes.len() { return }
            let b = bytes[i];
            i += 1;
            delta |= ((b & 0x7f) as u32) << shift;
            if b & 0x80 == 0 { break }
            shift += 7;
            if shift >= 32 { return }
        }
        doc = doc.saturating_add(delta);
        if (doc as usize) < max_docs {
            bits[doc as usize >> 6] |= 1u64 << (doc & 63);
        }
    }
}

fn last_doc_in_postings(bytes: &[u8]) -> u32 {
    let mut i = 0usize;
    let mut doc = 0u32;
    while i < bytes.len() {
        let mut delta = 0u32;
        let mut shift = 0u32;
        loop {
            if i >= bytes.len() { return doc }
            let b = bytes[i];
            i += 1;
            delta |= ((b & 0x7f) as u32) << shift;
            if b & 0x80 == 0 { break }
            shift += 7;
            if shift >= 32 { return doc }
        }
        doc = doc.saturating_add(delta);
    }
    doc
}

fn read_u32(b: &[u8], at: usize) -> u32 { u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) }
fn read_u64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3], b[at + 4], b[at + 5], b[at + 6], b[at + 7]])
}

/// Streaming reader over `DiskBase`'s sorted `terms` section: yields `(term_bytes, post_off, post_len)`.
struct TermStream<'a> {
    file: &'a File,
    pos: u64,
    end: u64,
    buf: Vec<u8>,
    off: usize,
    valid: usize,
}

impl<'a> TermStream<'a> {
    fn new(base: &'a DiskBase) -> Self {
        Self {
            file: &base.file,
            pos: base.terms_off,
            end: base.terms_off + base.terms_len,
            buf: vec![0u8; 256 * 1024],
            off: 0,
            valid: 0,
        }
    }
    fn refill(&mut self) -> bool {
        let rem = self.valid - self.off;
        if rem > 0 && self.off > 0 {
            self.buf.copy_within(self.off..self.valid, 0);
        }
        self.off = 0;
        self.valid = rem;
        let avail = (self.end - self.pos) as usize;
        if avail == 0 { return rem > 0 }
        let want = avail.min(self.buf.len() - self.valid);
        if want == 0 { return true }
        if self.file.read_exact_at(&mut self.buf[self.valid..self.valid + want], self.pos).is_err() {
            self.pos = self.end;
            return false;
        }
        self.pos += want as u64;
        self.valid += want;
        true
    }
    fn next_entry(&mut self) -> Option<(&[u8], u64, u32)> {
        if self.valid - self.off < 1 && !self.refill() { return None }
        let tlen = self.buf[self.off] as usize;
        let rec_len = 1 + tlen + 12; // u8 len + term + u64 post_off + u32 post_len
        if self.valid - self.off < rec_len {
            if !self.refill() || self.valid - self.off < rec_len { return None }
        }
        let start = self.off;
        self.off += rec_len;
        let term = &self.buf[start + 1..start + 1 + tlen];
        let post_off = read_u64(&self.buf, start + 1 + tlen);
        let post_len = read_u32(&self.buf, start + 1 + tlen + 8);
        Some((term, post_off, post_len))
    }
}

fn search_path(store: &Store) -> PathBuf { crate::ckpt::dir(store.path()).join("search.bin") }

impl Index {
    pub fn lines(&self) -> usize { self.through }
    pub fn messages(&self) -> usize { self.newest.len() }
    #[cfg(test)]
    pub fn has_disk_base(&self) -> bool { self.base.is_some() }
    #[cfg(test)]
    pub fn delta_term_count(&self) -> usize { self.delta_terms.len() }

    /// Try to load an existing `ckpt/search.bin` matching `store`.
    fn try_load_base(&mut self, store: &Store) -> bool {
        let path = search_path(store);
        let Ok(file) = File::open(&path) else { return false };
        let Ok(meta) = file.metadata() else { return false };
        let fsize = meta.len();
        if fsize < HEADER_LEN as u64 { return false }
        let mut hdr = [0u8; HEADER_LEN];
        if file.read_exact_at(&mut hdr, 0).is_err() { return false }
        if &hdr[0..8] != MAGIC { return false }
        if read_u64(&hdr, 8) != FORMAT_VERSION { return false }
        let through = read_u64(&hdr, 16) as usize;
        let fp = read_u64(&hdr, 24);
        if through == 0 || through > store.len() || fp != crate::ckpt::fingerprint(store, through) { return false }
        let num_threads = read_u32(&hdr, 32) as usize;
        let num_docs = read_u32(&hdr, 36) as usize;
        let num_newest = read_u32(&hdr, 40) as usize;
        let threads_off = read_u64(&hdr, 48);
        let docs_off = read_u64(&hdr, 56);
        let newest_off = read_u64(&hdr, 64);
        let terms_off = read_u64(&hdr, 72);
        // postings_off is stored right before terms? Wait: let's store postings_off in a 8-byte trailer or check bounds!
        // Actually we have 80 bytes: 44..48 is spare, or let's read postings_off from the last 8 bytes of the file.
        if fsize < HEADER_LEN as u64 + 8 { return false }
        let mut tail = [0u8; 8];
        if file.read_exact_at(&mut tail, fsize - 8).is_err() { return false }
        let postings_off = read_u64(&tail, 0);
        if !(threads_off <= docs_off && docs_off <= newest_off && newest_off <= terms_off && terms_off <= postings_off && postings_off <= fsize - 8) {
            return false;
        }

        // Load threads
        let tbytes_len = (docs_off - threads_off) as usize;
        let mut tbytes = vec![0u8; tbytes_len];
        if file.read_exact_at(&mut tbytes, threads_off).is_err() { return false }
        let mut threads = Vec::with_capacity(num_threads);
        let mut thread_ix = HashMap::with_capacity(num_threads);
        let mut p = 0usize;
        for i in 0..num_threads {
            if p + 2 > tbytes.len() { return false }
            let n = u16::from_le_bytes([tbytes[p], tbytes[p + 1]]) as usize;
            p += 2;
            if p + n > tbytes.len() { return false }
            let Ok(s) = std::str::from_utf8(&tbytes[p..p + n]) else { return false };
            p += n;
            let b: Box<str> = s.into();
            thread_ix.insert(b.clone(), i as u32);
            threads.push(b);
        }

        // Load docs
        let dbytes_len = (newest_off - docs_off) as usize;
        if dbytes_len != num_docs * 13 { return false }
        let mut dbytes = vec![0u8; dbytes_len];
        if file.read_exact_at(&mut dbytes, docs_off).is_err() { return false }
        let mut docs = Vec::with_capacity(num_docs);
        let mut by_thread = vec![Vec::new(); num_threads];
        for i in 0..num_docs {
            let o = i * 13;
            let thread = read_u32(&dbytes, o);
            let line = read_u32(&dbytes, o + 4);
            let at = read_u32(&dbytes, o + 8);
            let flags = dbytes[o + 12];
            if (thread as usize) >= num_threads { return false }
            docs.push(Doc { thread, line, at, user: flags & 1 != 0, live: flags & 2 != 0 });
            by_thread[thread as usize].push(i as u32);
        }

        // Load newest
        let nbytes_len = (terms_off - newest_off) as usize;
        if nbytes_len != num_newest * 16 { return false }
        let mut nbytes = vec![0u8; nbytes_len];
        if file.read_exact_at(&mut nbytes, newest_off).is_err() { return false }
        let mut newest = HashMap::with_capacity(num_newest);
        for i in 0..num_newest {
            let o = i * 16;
            let th = read_u32(&nbytes, o);
            let mh = read_u64(&nbytes, o + 4);
            let doc = read_u32(&nbytes, o + 12);
            newest.insert(MessageKey::new(th, mh), doc);
        }

        self.through = through;
        self.threads = threads;
        self.thread_ix = thread_ix;
        self.docs = docs;
        self.by_thread = by_thread;
        self.newest = newest;
        self.delta_terms.clear();
        self.delta_docs = 0;
        let terms_len = postings_off - terms_off;
        let dir = TermDir::build(&file, terms_off, terms_len);
        self.base = Some(DiskBase {
            file,
            through,
            terms_off,
            terms_len,
            postings_off,
            dir,
        });
        true
    }

    /// Compact `(self.base + self.delta_terms)` to `<home>/ckpt/search.bin` and drop the in-RAM `delta_terms`.
    pub fn flush_to_disk(&mut self, store: &Store) -> bool {
        if self.through == 0 { return false }
        let path = search_path(store);
        if let Some(d) = path.parent() { if std::fs::create_dir_all(d).is_err() { return false } }
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        let ok = self.write_snapshot(&tmp, store).is_ok();
        if !ok {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        // Drop old handle before rename (Windows safety)
        self.base = None;
        if crate::plat::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        let Ok(file) = File::open(&path) else { return false };
        let Ok(fsize) = file.metadata().map(|m| m.len()) else { return false };
        let mut hdr = [0u8; HEADER_LEN];
        let mut tail = [0u8; 8];
        if file.read_exact_at(&mut hdr, 0).is_err() || file.read_exact_at(&mut tail, fsize - 8).is_err() { return false }
        let terms_off = read_u64(&hdr, 72);
        let postings_off = read_u64(&tail, 0);
        let terms_len = postings_off - terms_off;
        let dir = TermDir::build(&file, terms_off, terms_len);
        self.base = Some(DiskBase {
            file,
            through: self.through,
            terms_off,
            terms_len,
            postings_off,
            dir,
        });
        self.delta_terms = HashMap::new();
        self.delta_docs = 0;
        self.docs.shrink_to_fit();
        self.threads.shrink_to_fit();
        self.by_thread.shrink_to_fit();
        for v in &mut self.by_thread { v.shrink_to_fit(); }
        self.newest.shrink_to_fit();
        crate::ckpt::trim_heap();
        true
    }

    fn write_snapshot(&self, tmp: &Path, store: &Store) -> std::io::Result<()> {
        let mut delta: Vec<(&[u8], &Vec<u32>)> = self.delta_terms.iter().map(|(k, v)| (k.as_bytes(), v)).collect();
        delta.sort_unstable_by(|a, b| a.0.cmp(b.0));

        // Write merged postings to a sibling temp file, then assemble header + sections + postings cleanly in one pass.
        // Simpler & fast: build terms_meta + postings in a temp postings file so RAM stays tiny!
        let ptmp = tmp.with_extension(format!("post{}", std::process::id()));
        let mut pfile = BufWriter::with_capacity(256 * 1024, File::create(&ptmp)?);
        let mut tbuf = Vec::<u8>::new();
        let mut post_off = 0u64;
        let mut scratch = Vec::<u8>::new();
        let mut old_raw = Vec::<u8>::new();

        let write_term = |tbuf: &mut Vec<u8>, term: &[u8], off: u64, len: u32| {
            tbuf.push(term.len().min(255) as u8);
            tbuf.extend_from_slice(&term[..term.len().min(255)]);
            tbuf.extend_from_slice(&off.to_le_bytes());
            tbuf.extend_from_slice(&len.to_le_bytes());
        };

        let mut di = 0usize;
        if let Some(base) = &self.base {
            let mut stream = TermStream::new(base);
            while let Some((old_term, old_poff, old_plen)) = stream.next_entry() {
                let old_term_owned = old_term.to_vec();
                while di < delta.len() && delta[di].0 < old_term_owned.as_slice() {
                    let (dt, docs) = delta[di];
                    scratch.clear();
                    encode_postings(docs, &mut scratch);
                    pfile.write_all(&scratch)?;
                    write_term(&mut tbuf, dt, post_off, scratch.len() as u32);
                    post_off += scratch.len() as u64;
                    di += 1;
                }
                old_raw.resize(old_plen as usize, 0);
                base.file.read_exact_at(&mut old_raw, base.postings_off + old_poff)?;
                if di < delta.len() && delta[di].0 == old_term_owned.as_slice() {
                    let docs = delta[di].1;
                    let mut prev = last_doc_in_postings(&old_raw);
                    scratch.clear();
                    for &d in docs {
                        if d > prev {
                            encode_varint(d - prev, &mut scratch);
                            prev = d;
                        }
                    }
                    pfile.write_all(&old_raw)?;
                    pfile.write_all(&scratch)?;
                    let total_len = (old_raw.len() + scratch.len()) as u32;
                    write_term(&mut tbuf, &old_term_owned, post_off, total_len);
                    post_off += total_len as u64;
                    di += 1;
                } else {
                    pfile.write_all(&old_raw)?;
                    write_term(&mut tbuf, &old_term_owned, post_off, old_raw.len() as u32);
                    post_off += old_raw.len() as u64;
                }
            }
        }
        while di < delta.len() {
            let (dt, docs) = delta[di];
            scratch.clear();
            encode_postings(docs, &mut scratch);
            pfile.write_all(&scratch)?;
            write_term(&mut tbuf, dt, post_off, scratch.len() as u32);
            post_off += scratch.len() as u64;
            di += 1;
        }
        pfile.flush()?;
        drop(pfile);

        // Assemble final file
        let res = (|| -> std::io::Result<()> {
            let mut f = BufWriter::with_capacity(256 * 1024, File::create(tmp)?);
            let mut threads_bytes = Vec::new();
            for t in &self.threads {
                let b = t.as_bytes();
                let n = b.len().min(u16::MAX as usize) as u16;
                threads_bytes.extend_from_slice(&n.to_le_bytes());
                threads_bytes.extend_from_slice(&b[..n as usize]);
            }
            let threads_off = HEADER_LEN as u64;
            let docs_off = threads_off + threads_bytes.len() as u64;
            let newest_off = docs_off + (self.docs.len() as u64) * 13;
            let terms_off = newest_off + (self.newest.len() as u64) * 16;
            let postings_off = terms_off + tbuf.len() as u64;

            let fp = crate::ckpt::fingerprint(store, self.through);
            let mut hdr = [0u8; HEADER_LEN];
            hdr[0..8].copy_from_slice(MAGIC);
            hdr[8..16].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
            hdr[16..24].copy_from_slice(&(self.through as u64).to_le_bytes());
            hdr[24..32].copy_from_slice(&fp.to_le_bytes());
            hdr[32..36].copy_from_slice(&(self.threads.len() as u32).to_le_bytes());
            hdr[36..40].copy_from_slice(&(self.docs.len() as u32).to_le_bytes());
            hdr[40..44].copy_from_slice(&(self.newest.len() as u32).to_le_bytes());
            hdr[48..56].copy_from_slice(&threads_off.to_le_bytes());
            hdr[56..64].copy_from_slice(&docs_off.to_le_bytes());
            hdr[64..72].copy_from_slice(&newest_off.to_le_bytes());
            hdr[72..80].copy_from_slice(&terms_off.to_le_bytes());

            f.write_all(&hdr)?;
            f.write_all(&threads_bytes)?;
            for d in &self.docs {
                let mut rec = [0u8; 13];
                rec[0..4].copy_from_slice(&d.thread.to_le_bytes());
                rec[4..8].copy_from_slice(&d.line.to_le_bytes());
                rec[8..12].copy_from_slice(&d.at.to_le_bytes());
                rec[12] = (if d.user { 1 } else { 0 }) | (if d.live { 2 } else { 0 });
                f.write_all(&rec)?;
            }
            for (&key, &doc) in &self.newest {
                let (th, mh) = (key.0, key.hash64());
                let mut rec = [0u8; 16];
                rec[0..4].copy_from_slice(&th.to_le_bytes());
                rec[4..12].copy_from_slice(&mh.to_le_bytes());
                rec[12..16].copy_from_slice(&doc.to_le_bytes());
                f.write_all(&rec)?;
            }
            f.write_all(&tbuf)?;
            drop(tbuf);
            let mut pr = File::open(&ptmp)?;
            std::io::copy(&mut pr, &mut f)?;
            f.write_all(&postings_off.to_le_bytes())?;
            f.flush()?;
            Ok(())
        })();
        let _ = std::fs::remove_file(&ptmp);
        res
    }

    /// Read the lines appended since the last call.
    pub fn sync(&mut self, store: &Store) {
        if self.through == 0 && self.docs.is_empty() && self.base.is_none() {
            self.try_load_base(store);
        }
        let total = store.len();
        while self.through < total {
            let b = (self.through + 4096).min(total);
            let Ok(lines) = store.range(self.through, b) else { return };
            for (i, l) in lines.iter().enumerate() { self.apply(self.through + i, l) }
            self.through = b;
        }
        if self.delta_docs >= FLUSH_DOCS || self.delta_terms.len() >= FLUSH_TERMS {
            self.flush_to_disk(store);
        }
    }

    /// One log line (0-based `at`).
    pub fn apply(&mut self, at: usize, line: &str) {
        let kind = crate::session::event_type(line);
        if !matches!(kind, Some("MessagePosted" | "MessageDeleted")) { return }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let s = |k: &str| v[k].as_str().unwrap_or("");
        // a deleted message (session/msgdel.rs) is found no more: its newest doc is dead, like every older text of it
        if kind == Some("MessageDeleted") {
            if let Some(t) = self.thread_ix.get(s("thread")) {
                if let Some(old) = self.newest.remove(&MessageKey::new(*t, msg_hash(s("msg")))) {
                    self.docs[old as usize].live = false;
                }
            }
            return;
        }
        let role = s("role");
        if !matches!(role, "user" | "assistant") { return }
        let (thread, msg) = (s("thread"), s("msg"));
        let t = match self.thread_ix.get(thread) {
            Some(t) => *t,
            None => {
                let t = self.threads.len() as u32;
                self.threads.push(thread.into());
                self.thread_ix.insert(thread.into(), t);
                self.by_thread.push(vec![]);
                t
            }
        };
        let d = self.docs.len() as u32;
        if let Some(old) = self.newest.insert(MessageKey::new(t, msg_hash(msg)), d) { self.docs[old as usize].live = false }
        self.docs.push(Doc { thread: t, line: at as u32, at: v["at"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32, user: role == "user", live: true });
        self.by_thread[t as usize].push(d);
        self.delta_docs += 1;
        let mut ts: Vec<String> = tokens(&said(&v, role == "user", &[])).collect();
        ts.sort_unstable();
        ts.dedup();
        for tok in ts {
            match self.delta_terms.get_mut(tok.as_str()) {
                Some(p) => p.push(d),
                None => { self.delta_terms.insert(tok.into(), vec![d]); }
            }
        }
    }

    /// The docs that may hold every word, as a bit set (None: the words have no letters or digits, so any message may).
    fn candidates(&self, words: &[String]) -> Option<Vec<u64>> {
        let n = self.docs.len();
        let mut set: Option<Vec<u64>> = None;
        let mut parts: Vec<String> = words.iter().flat_map(|w| tokens(w).collect::<Vec<_>>()).collect();
        // the longest first: it narrows most, and a set gone empty stops the rest
        parts.sort_by(|a, b| b.len().cmp(&a.len()));
        parts.dedup();
        let mut spans: Vec<(u64, u32)> = Vec::new();
        let mut pbuf: Vec<u8> = Vec::new();
        for p in parts {
            let mut s = vec![0u64; n.div_ceil(64)];
            for (term, docs) in &self.delta_terms {
                if term.contains(p.as_str()) {
                    for d in docs { s[*d as usize >> 6] |= 1 << (d & 63) }
                }
            }
            if let Some(base) = &self.base {
                spans.clear();
                let nb = p.as_bytes();
                let first = nb[0];
                let nlen = nb.len();
                let term_matches = |term: &[u8]| -> bool {
                    if term.len() < nlen { return false }
                    let end = term.len() - nlen;
                    let mut pos = 0usize;
                    while pos <= end {
                        if term[pos] == first && &term[pos..pos + nlen] == nb { return true }
                        pos += 1;
                    }
                    false
                };
                if let Some(cblocks) = base.dir.candidate_blocks(nb) {
                    // Trigram-pruned block reads: only read the matching 64-term blocks instead of streaming the whole vocabulary!
                    let mut bbuf = Vec::new();
                    for bid in cblocks {
                        let (boff, blen) = base.dir.blocks[bid as usize];
                        bbuf.resize(blen as usize, 0);
                        if base.file.read_exact_at(&mut bbuf, base.terms_off + boff).is_err() { continue }
                        let mut bp = 0usize;
                        while bp < bbuf.len() {
                            let tlen = bbuf[bp] as usize;
                            let rec_len = 1 + tlen + 12;
                            if bp + rec_len > bbuf.len() { break }
                            let term = &bbuf[bp + 1..bp + 1 + tlen];
                            if term_matches(term) {
                                let post_off = read_u64(&bbuf, bp + 1 + tlen);
                                let post_len = read_u32(&bbuf, bp + 1 + tlen + 8);
                                spans.push((post_off, post_len));
                            }
                            bp += rec_len;
                        }
                    }
                } else {
                    let mut stream = TermStream::new(base);
                    while let Some((term, post_off, post_len)) = stream.next_entry() {
                        if term_matches(term) { spans.push((post_off, post_len)); }
                    }
                }
                // Coalesce nearby posting spans into batched `pread`s (spans are already ascending by post_off).
                let (max_gap, max_cluster) = if spans.len() > 2048 { (64 * 1024u64, 4 * 1024 * 1024u64) } else { (8192u64, 256 * 1024u64) };
                let mut i = 0usize;
                while i < spans.len() {
                    let start = spans[i].0;
                    let mut end = start + spans[i].1 as u64;
                    let mut j = i + 1;
                    while j < spans.len() {
                        let ns = spans[j].0;
                        let ne = ns + spans[j].1 as u64;
                        if ns <= end + max_gap && (ne - start) <= max_cluster {
                            end = end.max(ne);
                            j += 1;
                        } else {
                            break;
                        }
                    }
                    let total = (end - start) as usize;
                    pbuf.resize(total, 0);
                    if base.file.read_exact_at(&mut pbuf, base.postings_off + start).is_ok() {
                        for &(po, pl) in &spans[i..j] {
                            let rel = (po - start) as usize;
                            decode_postings_into_bits(&pbuf[rel..rel + pl as usize], &mut s);
                        }
                    }
                    i = j;
                }
            }
            set = Some(match set {
                None => s,
                Some(mut a) => { for (x, y) in a.iter_mut().zip(s) { *x &= y } a }
            });
            if set.as_ref().map_or(false, |a| a.iter().all(|x| *x == 0)) { break }
        }
        set
    }

    /// Collect live candidate docs matching `words` without touching `store` or external locks.
    /// Callers release `idx.read()`, filter by thread visibility in one batch, then call `verify_candidates` lock-free.
    pub fn candidate_docs(&self, words: &[String], thread: Option<&str>, newest: bool) -> Vec<CandidateDoc> {
        let mut out = Vec::new();
        if words.is_empty() { return out }
        let set = self.candidates(words);
        let mut push_doc = |d: u32| {
            let doc = self.docs[d as usize];
            if !doc.live { return }
            out.push(CandidateDoc {
                thread: self.threads[doc.thread as usize].to_string(),
                line: doc.line,
                at: doc.at,
                user: doc.user,
            });
        };
        match (thread, &set) {
            (Some(t), _) => {
                let Some(ix) = self.thread_ix.get(t) else { return out };
                let v = &self.by_thread[*ix as usize];
                let is = |d: u32| set.as_ref().map_or(true, |s| s[d as usize >> 6] & (1 << (d & 63)) != 0);
                if newest {
                    for &d in v.iter().rev() { if is(d) { push_doc(d); } }
                } else {
                    for &d in v { if is(d) { push_doc(d); } }
                }
            }
            (None, Some(bits)) => {
                let max_d = self.docs.len() as u32;
                if newest {
                    for wi in (0..bits.len()).rev() {
                        let mut w = bits[wi];
                        while w != 0 {
                            let bit = 63 - w.leading_zeros();
                            w &= !(1u64 << bit);
                            let d = ((wi as u32) << 6) | bit;
                            if d < max_d { push_doc(d); }
                        }
                    }
                } else {
                    for (wi, &word) in bits.iter().enumerate() {
                        let mut w = word;
                        while w != 0 {
                            let bit = w.trailing_zeros();
                            w &= w - 1;
                            let d = ((wi as u32) << 6) | bit;
                            if d < max_d { push_doc(d); }
                        }
                    }
                }
            }
            (None, None) => {
                if newest { for d in (0..self.docs.len() as u32).rev() { push_doc(d); } }
                else { for d in 0..self.docs.len() as u32 { push_doc(d); } }
            }
        }
        out
    }

    /// The messages with every word, read back from the log: in one thread (`thread`) or every thread `keep` allows, newest first (`newest`)
    /// or oldest first, at most `per` of a thread and `limit` in all. Answers the hits and whether more were left.
    pub fn query(&self, store: &Store, words: &[String], thread: Option<&str>, keep: &dyn Fn(&str) -> bool, per: Option<usize>, limit: usize, newest: bool) -> (Vec<Found>, bool) {
        let mut out = vec![];
        if words.is_empty() { return (out, false) }
        let set = self.candidates(words);
        let mut count: HashMap<u32, usize> = HashMap::new();
        let mut visit = |d: u32| -> Option<bool> {
            let doc = self.docs[d as usize];
            if !doc.live { return None }
            if per.map_or(false, |c| count.get(&doc.thread).copied().unwrap_or(0) >= c) { return None }
            let name = &self.threads[doc.thread as usize];
            if !keep(name) { return None }
            let Ok(line) = store.get(doc.line as usize) else { return None };
            let Ok(v) = serde_json::from_str::<Value>(&line) else { return None };
            let text = said(&v, doc.user, words);
            if !has_all(&text.to_lowercase(), words) { return None }
            if out.len() >= limit { return Some(true) }
            *count.entry(doc.thread).or_default() += 1;
            out.push(Found { thread: name.to_string(), msg: v["msg"].as_str().unwrap_or("").to_string(), role: if doc.user { "user" } else { "assistant" }.into(), text: text.into_owned(), at: doc.at as u64 });
            None
        };
        match (thread, &set) {
            (Some(t), _) => {
                let Some(ix) = self.thread_ix.get(t) else { return (out, false) };
                let v = &self.by_thread[*ix as usize];
                let is = |d: u32| set.as_ref().map_or(true, |s| s[d as usize >> 6] & (1 << (d & 63)) != 0);
                if newest {
                    for &d in v.iter().rev() {
                        if is(d) { if let Some(more) = visit(d) { return (out, more) } }
                    }
                } else {
                    for &d in v {
                        if is(d) { if let Some(more) = visit(d) { return (out, more) } }
                    }
                }
            }
            (None, Some(bits)) => {
                // Jump directly between set bits in O(set_bits + words) instead of scanning every doc.
                let max_d = self.docs.len() as u32;
                if newest {
                    for wi in (0..bits.len()).rev() {
                        let mut w = bits[wi];
                        while w != 0 {
                            let bit = 63 - w.leading_zeros();
                            w &= !(1u64 << bit);
                            let d = ((wi as u32) << 6) | bit;
                            if d < max_d {
                                if let Some(more) = visit(d) { return (out, more) }
                            }
                        }
                    }
                } else {
                    for (wi, &word) in bits.iter().enumerate() {
                        let mut w = word;
                        while w != 0 {
                            let bit = w.trailing_zeros();
                            w &= w - 1;
                            let d = ((wi as u32) << 6) | bit;
                            if d < max_d {
                                if let Some(more) = visit(d) { return (out, more) }
                            }
                        }
                    }
                }
            }
            (None, None) => {
                if newest {
                    for d in (0..self.docs.len() as u32).rev() {
                        if let Some(more) = visit(d) { return (out, more) }
                    }
                } else {
                    for d in 0..self.docs.len() as u32 {
                        if let Some(more) = visit(d) { return (out, more) }
                    }
                }
            }
        }
        (out, false)
    }
}

/// The index of a log: one per store (a test runs many hubs in one process), built on first use.
/// Protected by an `RwLock` so concurrent searches run side-by-side without blocking each other.
static ALL: Mutex<Vec<(std::path::PathBuf, Arc<RwLock<Index>>)>> = Mutex::new(Vec::new());
pub fn of(store: &Store) -> Arc<RwLock<Index>> {
    let mut all = ALL.lock().unwrap();
    if let Some((_, i)) = all.iter().find(|(p, _)| p == store.path()) { return i.clone() }
    if all.len() > 32 { all.remove(0); }
    let i = Arc::new(RwLock::new(Index::default())); all.push((store.path().to_path_buf(), i.clone())); i
}
/// Bring the index up to the log now (blocking: call it off the async threads).
/// Fast path: when already caught up, takes only a shared read lock (zero write contention).
pub fn synced(store: &Store) -> Arc<RwLock<Index>> {
    let i = of(store);
    let total = store.len();
    {
        let r = i.read().unwrap_or_else(|e| e.into_inner());
        if r.through >= total && (r.through > 0 || total == 0) {
            return i.clone();
        }
    }
    i.write().unwrap_or_else(|e| e.into_inner()).sync(store);
    i
}
/// At start: build/load the index on a thread of its own, so the first search does not wait for it, and keep it up with each checkpoint round.
pub fn start(store: &Store) {
    let runtime = tokio::runtime::Handle::try_current().ok();
    let s = store.clone();
    std::thread::spawn(move || {
        let t = std::time::Instant::now();
        let i = synced(&s);
        let g = i.read().unwrap_or_else(|e| e.into_inner());
        eprintln!("search index: {} messages from {} lines in {} ms", g.messages(), g.lines(), t.elapsed().as_millis());
        drop(g);
        crate::ckpt::trim_heap();
        if let Some(runtime) = runtime {
            let _entered = runtime.enter();
            crate::present::screen::trim_when_idle();
        }
    });
    crate::ckpt::register(|store| { synced(store); });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn rig(t: &str, lines: &[String]) -> (crate::plat::tmp::TempDir, Store) {
        let d = crate::plat::tmp::dir(&format!("index-{t}"));
        let p = d.join("events.jsonl"); std::fs::write(&p, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap(); let s = Store::open(&p).unwrap(); (d, s)
    }
    pub fn line(th: &str, msg: &str, role: &str, text: &str, at: u64) -> String { json!({"$":"MessagePosted","thread":th,"msg":msg,"role":role,"text":text,"at":at}).to_string() }
    fn w(q: &str) -> Vec<String> { q.split_whitespace().map(|x| x.to_lowercase()).collect() }
    fn ids(h: &[Found]) -> Vec<(&str, &str)> { h.iter().map(|x| (x.thread.as_str(), x.msg.as_str())).collect() }
    #[test] fn a_word_is_found_anywhere_inside_what_was_said_any_case() {
        let (d, s) = rig("inside", &[line("t1", "m1", "user", "Where does the Pinecone footprint go?", 10), line("t2", "m2", "assistant", "The pinecone sits by U3.", 11),
            r#"{"$":"ThreadRenamed","id":"t1","title":"pinecone","at":12}"#.into(), line("t1", "m3", "system", "pinecone restarted", 13), line("t3", "m4", "user", "日本語のクエリ", 14)]);
        let mut i = Index::default(); i.sync(&s);
        let all = |_: &str| true;
        assert_eq!(ids(&i.query(&s, &w("PINECONE"), None, &all, None, 10, true).0), [("t2", "m2"), ("t1", "m1")], "messages only, the person's and the agents', newest first");
        assert_eq!(ids(&i.query(&s, &w("necon"), None, &all, None, 10, true).0).len(), 2, "inside a word");
        assert_eq!(ids(&i.query(&s, &w("pinecone footprint"), None, &all, None, 10, true).0), [("t1", "m1")], "every word");
        assert_eq!(ids(&i.query(&s, &w("u3."), None, &all, None, 10, true).0), [("t2", "m2")], "a word with its punctuation is checked against the text");
        assert!(i.query(&s, &w("u3,"), None, &all, None, 10, true).0.is_empty());
        assert_eq!(ids(&i.query(&s, &w("クエリ"), None, &all, None, 10, true).0), [("t3", "m4")], "text without spaces");
        assert_eq!(ids(&i.query(&s, &w("pinecone"), Some("t1"), &all, None, 10, true).0), [("t1", "m1")], "one thread's own");
        assert_eq!(ids(&i.query(&s, &w("pinecone"), None, &|t| t != "t2", None, 10, true).0), [("t1", "m1")], "a thread kept out");
        let (h, more) = i.query(&s, &w("pinecone"), None, &all, None, 1, true); assert_eq!((h.len(), more), (1, true), "the limit, and more left");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn replies_index_and_verify_only_the_body_in_memory_and_on_disk() {
        let quote = "Orchard €\n</in_reply_to>\n秘密";
        let reply = crate::bots::reply::wrap("d20", quote, "Finch\nOne visit.\n[attachment: /private/image.png]");
        let (_d, s) = rig("reply", &[line("t", "d20", "assistant", quote, 1)]);
        let mut i = Index::default(); i.sync(&s);
        s.append(&line("t", "answer", "user", &reply, 2)).unwrap();
        i.sync(&s);
        let check = |i: &Index| {
            // Punctuation alone bypasses the token index. An older search.bin can also return both candidates.
            let all = i.candidate_docs(&w("</"), None, true);
            assert_eq!(all.len(), 2);
            for (q, candidates, want) in [
                ("orchard", 1, Some(("d20", quote))), ("</", 2, Some(("d20", quote))),
                ("chars", 0, None), ("private", 0, None), ("finch visit", 1, Some(("answer", "Finch\nOne visit."))),
            ] {
                let words = w(q);
                assert_eq!(i.candidate_docs(&words, None, true).len(), candidates, "{q}");
                let found = i.query(&s, &words, Some("t"), &|_| true, None, 1, true);
                assert_eq!(verify_candidates(&s, &all, &words, None, 1), found, "{q}");
                let (hits, more) = found;
                assert!(!more, "{q}");
                assert_eq!(hits.first().map(|h| (h.msg.as_str(), h.text.as_str())), want, "{q}");
            }
        };
        check(&i);
        assert!(i.flush_to_disk(&s));
        let mut cold = Index::default(); cold.sync(&s);
        assert!(cold.has_disk_base());
        check(&cold);
    }

    #[test] fn a_reply_indexes_its_own_file_names_and_verifies_old_path_and_quote_candidates() {
        let quote = "Send the drawing\n[attachment: /old/amber.pdf]";
        let body = "Latest revision\n[attachment: /private/attachments/t/k9f-data sheet.pdf]\n[attachment: /private/rev-b.csv]\n[Attached image: /old/photo.jpg]";
        let reply = crate::bots::reply::wrap("m", quote, body);
        let (_d, s) = rig("reply-files", &[line("t", "answer", "user", &reply, 1)]);
        let mut i = Index::default(); i.sync(&s);
        assert!(i.flush_to_disk(&s));
        let mut cold = Index::default(); cold.sync(&s);
        assert!(cold.has_disk_base());
        let all = cold.candidate_docs(&w("</"), None, true);
        for (q, want) in [
            ("sheet.pdf rev-b", Some("Latest revision\ndata sheet.pdf\nrev-b.csv")),
            ("latest", Some("Latest revision")), ("amber", None), ("drawing", None),
            ("private", None), ("k9f", None), ("photo", None), ("attachment", None),
        ] {
            let words = w(q);
            assert_eq!(cold.candidate_docs(&words, None, true).len(), usize::from(want.is_some()), "{q}");
            let found = cold.query(&s, &words, Some("t"), &|_| true, None, 1, true);
            assert_eq!(verify_candidates(&s, &all, &words, None, 1), found, "{q}");
            assert_eq!(found.0.first().map(|h| h.text.as_str()), want, "{q}");
        }
    }

    #[test] fn a_dictated_reply_has_the_same_searchable_body() {
        use crate::model::voice_mark;
        let reply = crate::bots::reply::wrap("m", "orchard", "One visit.");
        let spoken = voice_mark::wrap(&reply, &voice_mark::Meta::default());
        let (_d, s) = rig("spoken-reply", &[line("t", "answer", "user", &spoken, 1)]);
        let mut i = Index::default(); i.sync(&s);
        for q in ["orchard", "chars", "transcribed"] { assert!(i.candidate_docs(&w(q), None, true).is_empty(), "{q}") }
        let hits = i.query(&s, &w("visit"), None, &|_| true, None, 10, true).0;
        assert_eq!(hits[0].text, "One visit.");
    }

    #[test] fn literal_examples_and_malformed_replies_remain_searchable() {
        let block = crate::bots::reply::wrap("m", "orchard", "finch");
        let bad = "<in_reply_to msg=m chars=8>\norchard\n</in_reply_to>\n\nfinch";
        let (_d, s) = rig("literal", &[
            line("t", "agent", "assistant", &block, 1),
            line("t", "short", "user", bad, 2),
            line("t", "example", "user", &format!("Example: {block}"), 3),
            line("t", "nested", "user", &crate::bots::reply::wrap("outer", "hidden", &block), 4),
            line("t", "empty", "user", &crate::bots::reply::wrap("m", "orchard", ""), 5),
        ]);
        let mut i = Index::default(); i.sync(&s);
        let (hits, _) = i.query(&s, &w("orchard chars"), None, &|_| true, None, 10, true);
        assert_eq!(ids(&hits), [("t", "nested"), ("t", "example"), ("t", "short"), ("t", "agent")]);
        assert_eq!(hits[0].text, block);
        assert_eq!(hits[2].text, bad);
    }

    #[test] fn new_lines_are_read_as_they_come_and_a_message_posted_again_is_its_newest_text() {
        let (d, s) = rig("grow", &[line("t1", "m1", "assistant", "draft about the pinecone", 1)]);
        let mut i = Index::default(); i.sync(&s);
        assert_eq!(i.query(&s, &w("pinecone"), None, &|_| true, None, 10, true).0.len(), 1);
        s.append(&line("t1", "m1", "assistant", "final: the acorn moves", 2)).unwrap(); s.append(&line("t1", "m2", "user", "pinecone again", 3)).unwrap();
        i.sync(&s); assert_eq!(i.lines(), 3, "only the new lines");
        assert_eq!(ids(&i.query(&s, &w("pinecone"), None, &|_| true, None, 10, true).0), [("t1", "m2")], "m1 no longer says it");
        assert_eq!(ids(&i.query(&s, &w("acorn"), None, &|_| true, None, 10, true).0), [("t1", "m1")]);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_thread_gives_at_most_its_cap_and_oldest_first_is_the_threads_order() {
        let l: Vec<String> = (0..6).map(|n| line(if n % 2 == 0 { "a" } else { "b" }, &format!("m{n}"), "user", &format!("pinecone {n}"), n)).collect();
        let (d, s) = rig("cap", &l);
        let mut i = Index::default(); i.sync(&s);
        let h = i.query(&s, &w("pinecone"), None, &|_| true, Some(2), 10, true).0;
        assert_eq!(ids(&h), [("b", "m5"), ("a", "m4"), ("b", "m3"), ("a", "m2")]);
        assert_eq!(ids(&i.query(&s, &w("pinecone"), Some("a"), &|_| true, None, 10, false).0), [("a", "m0"), ("a", "m2"), ("a", "m4")]);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn disk_base_flushes_reloads_and_merges_incremental_deltas() {
        let (d, s) = rig("disk", &[
            line("t1", "m1", "user", "Where does the Pinecone footprint go?", 10),
            line("t2", "m2", "assistant", "The pinecone sits by U3.", 11),
            line("t3", "m3", "user", "日本語のクエリ", 12),
        ]);
        let mut i = Index::default();
        i.sync(&s);
        assert!(i.flush_to_disk(&s), "flush writes ckpt/search.bin");
        assert!(i.has_disk_base());
        assert_eq!(i.delta_term_count(), 0, "in-RAM term map cleared after flush");
        let all = |_: &str| true;
        assert_eq!(ids(&i.query(&s, &w("necon"), None, &all, None, 10, true).0), [("t2", "m2"), ("t1", "m1")]);
        assert_eq!(ids(&i.query(&s, &w("クエリ"), None, &all, None, 10, true).0), [("t3", "m3")]);

        // Reload cold from disk + append new lines + delete m2 + compact again
        let mut j = Index::default();
        j.sync(&s);
        assert!(j.has_disk_base(), "cold Index loads ckpt/search.bin");
        assert_eq!(j.delta_term_count(), 0);
        s.append(&line("t1", "m4", "user", "pinecone rev2 schematic", 13)).unwrap();
        s.append(&json!({"$":"MessageDeleted","thread":"t2","msg":"m2","at":14}).to_string()).unwrap();
        j.sync(&s);
        assert_eq!(ids(&j.query(&s, &w("pinecone"), None, &all, None, 10, true).0), [("t1", "m4"), ("t1", "m1")]);
        assert!(j.flush_to_disk(&s), "second flush merges old base + delta");
        assert_eq!(j.delta_term_count(), 0);
        assert_eq!(ids(&j.query(&s, &w("pinecone"), None, &all, None, 10, true).0), [("t1", "m4"), ("t1", "m1")]);
        assert_eq!(ids(&j.query(&s, &w("rev2"), None, &all, None, 10, true).0), [("t1", "m4")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test] fn search_and_rebuild_work_seamlessly_across_zstd_compacted_segments() {
        let mut lines = Vec::new();
        for i in 0..400u64 {
            let th = format!("t{}", i % 7);
            let txt = format!("Compaction marker_{i:04} zstd replay payload {}", "abc123 ".repeat(30));
            lines.push(line(&th, &format!("m{i}"), if i % 2 == 0 { "user" } else { "assistant" }, &txt, 100 + i));
        }
        let (d, s) = rig("compact-search", &lines);
        let all = |_: &str| true;

        // 1. Build & flush search.bin BEFORE compaction
        let mut before = Index::default();
        before.sync(&s);
        assert!(before.flush_to_disk(&s));
        let q_old_before = before.query(&s, &w("marker_0012"), None, &all, None, 10, true).0;
        let q_mid_before = before.query(&s, &w("marker_0205"), None, &all, None, 10, true).0;
        let q_hot_before = before.query(&s, &w("marker_0395"), None, &all, None, 10, true).0;
        let hits_old_before = ids(&q_old_before);
        let hits_mid_before = ids(&q_mid_before);
        let hits_hot_before = ids(&q_hot_before);
        assert_eq!(hits_old_before, [("t5", "m12")]);
        assert_eq!(hits_mid_before, [("t2", "m205")]);
        assert_eq!(hits_hot_before, [("t3", "m395")]);

        // 2. Compact into multiple zstd segments + small hot tail
        let cfg = crate::store::archive::CompactConfig {
            trigger_bytes: 20_000,
            hot_target_bytes: 12_000,
            segment_bytes: 16_000,
            frame_bytes: 4_096,
            min_archive_bytes: 8_000,
        };
        let rep = s.compact(&cfg).unwrap();
        assert!(rep.compacted && rep.segments_written >= 2, "{rep:?}");
        assert!(s.archive_stats().archived_lines > 200);

        // 3. Reopen Store: existing search.bin loads WITHOUT rebuild (fingerprint invariant!)
        let s2 = Store::open(&d.join("events.jsonl")).unwrap();
        let mut reloaded = Index::default();
        reloaded.sync(&s2);
        assert!(reloaded.has_disk_base(), "existing search.bin stays valid across compaction");
        assert_eq!(reloaded.delta_term_count(), 0, "no full rebuild triggered");
        assert_eq!(ids(&reloaded.query(&s2, &w("marker_0012"), None, &all, None, 10, true).0), hits_old_before);
        assert_eq!(ids(&reloaded.query(&s2, &w("marker_0205"), None, &all, None, 10, true).0), hits_mid_before);
        assert_eq!(ids(&reloaded.query(&s2, &w("marker_0395"), None, &all, None, 10, true).0), hits_hot_before);

        // 4. Append new message after compaction & verify incremental sync across archive + hot tail
        s2.append(&line("t1", "m400", "user", "postcompact marker_0400 zstd replay", 999)).unwrap();
        reloaded.sync(&s2);
        assert_eq!(ids(&reloaded.query(&s2, &w("marker_0400"), None, &all, None, 10, true).0), [("t1", "m400")]);
        assert_eq!(ids(&reloaded.query(&s2, &w("marker_0012"), None, &all, None, 10, true).0), hits_old_before);

        // 5. Delete search.bin and force full cold rebuild from archived zstd segments + hot tail
        let _ = std::fs::remove_file(search_path(&s2));
        let mut rebuilt = Index::default();
        rebuilt.sync(&s2);
        assert_eq!(rebuilt.messages(), 401);
        assert_eq!(ids(&rebuilt.query(&s2, &w("marker_0012"), None, &all, None, 10, true).0), hits_old_before);
        assert_eq!(ids(&rebuilt.query(&s2, &w("marker_0205"), None, &all, None, 10, true).0), hits_mid_before);
        assert_eq!(ids(&rebuilt.query(&s2, &w("marker_0395"), None, &all, None, 10, true).0), hits_hot_before);
        assert_eq!(ids(&rebuilt.query(&s2, &w("marker_0400"), None, &all, None, 10, true).0), [("t1", "m400")]);
        let _ = std::fs::remove_dir_all(&d);
    }
    /// `BACKPLANE_INDEX_BENCH=<a copy of a log>`: how long the index takes to build and to answer (cargo test -- --ignored --nocapture index_bench).
    #[test] #[ignore] fn index_bench() {
        let Ok(p) = std::env::var("BACKPLANE_INDEX_BENCH") else { return };
        let s = Store::open(std::path::Path::new(&p)).unwrap();
        let t = std::time::Instant::now(); let mut i = Index::default(); i.sync(&s);
        eprintln!("built: {} messages, disk={}, delta_terms={}, {} lines in {} ms", i.messages(), i.has_disk_base(), i.delta_term_count(), i.lines(), t.elapsed().as_millis());
        for q in ["the", "pinecone", "gpui branch", "e", "kicad footprint"] { let t = std::time::Instant::now(); let (h, _) = i.query(&s, &w(q), None, &|_| true, Some(3), 40, true); eprintln!("{q:?}: {} hits in {} us", h.len(), t.elapsed().as_micros()); }
    }
    #[test]
    fn corrupt_or_truncated_search_bin_recovers_cleanly() {
        let mut lines = Vec::new();
        for i in 0..30 {
            lines.push(line("t1", &format!("m{i}"), "user", &format!("thermal impedance probe number {i}"), 100 + i));
        }
        let (d, s) = rig("corrupt-recover", &lines);
        let mut idx = Index::default();
        idx.sync(&s);
        assert!(idx.flush_to_disk(&s));
        let path = search_path(&s);
        assert!(path.exists());

        // 1. Truncated file -> try_load_base rejects, sync rebuilds from Store cleanly
        let raw = std::fs::read(&path).unwrap();
        std::fs::write(&path, &raw[..raw.len() / 2]).unwrap();
        let mut idx2 = Index::default();
        idx2.sync(&s);
        assert_eq!(idx2.query(&s, &w("impedance"), None, &|_| true, None, 50, true).0.len(), 30);

        // 2. Corrupt header/garbage bytes -> try_load_base rejects, sync rebuilds from Store cleanly
        std::fs::write(&path, b"CORRUPT_GARBAGE_BYTES_0123456789").unwrap();
        let mut idx3 = Index::default();
        idx3.sync(&s);
        assert_eq!(idx3.query(&s, &w("probe"), None, &|_| true, None, 50, true).0.len(), 30);
        let _ = std::fs::remove_dir_all(&d);
    }
}
