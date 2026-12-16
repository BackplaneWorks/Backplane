//! Per-direction /far/ws pack1 state. A connection starts empty. The reliable,
//! ordered WebSocket is the acknowledgement for this *transport* dictionary.
//! FarStore acknowledgements and RPC request IDs still have their own lifetimes.
//!
//! [tag][sequence][kind | coding][optional rpc id][payload]
//! Integers use unsigned LEB128. A reference is a distance in the bounded
//! dictionary of decoded bodies, never a pointer into another peer or socket.
use super::{far::Item, farprefetch::DeltaFrame, peerws::*};
use crate::cbor;
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use serde_json::{Value, json};
use std::{collections::VecDeque, io::Write};

pub(super) const TAG: u8 = 9;
pub(super) const FEATURE: &str = "pack1.2";
const RAW: u8 = 0;
const REQUEST: u8 = 1;
const REPLY: u8 = 2;
const LIVE: u8 = 3;
const FEED: u8 = 4;
const TABLE: u8 = 5;
const LIVE_END: u8 = 6;
const FULL: u8 = 0;
const ZLIB: u8 = 0x10;
const REF: u8 = 0x20;
const PATCH: u8 = 0x30;
const SPARSE: u8 = 0x40;
const ROWS: u8 = 0x50;
const STREAM: u8 = 0x60;
const STREAM_PATCH: u8 = 0x80;
const SYMBOLS: u8 = 0xa0;
const SEEN: u8 = 0xb0;
const PREDICT: u8 = 0xc0;
const UUID_TEXT: u8 = 0x90;
#[path = "../../../wire_stream.rs"]
mod stream;
const ZERO_RUNS: u8 = 0x70;
const CAP: usize = 4 << 20;
const SLOTS: usize = 64;
pub(super) const BATCH: usize = 32;

pub(super) fn offered(v: &Value) -> bool {
    v["k"] == "hello"
        && v["proto"]["min"].as_u64().is_some_and(|n| n <= 2)
        && v["proto"]["max"].as_u64().is_some_and(|n| n >= 2)
        && v["features"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|x| x == FEATURE))
}

pub(super) fn put(out: &mut Vec<u8>, mut i: u64) {
    while i >= 128 {
        out.push(i as u8 | 128);
        i >>= 7;
    }
    out.push(i as u8);
}
fn get(b: &mut &[u8]) -> Option<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let x = b.split_off_first().copied()?;
        if shift == 63 && x > 1 {
            return None;
        }
        n |= ((x & 127) as u64) << shift;
        if x < 128 {
            return Some(n);
        }
    }
    None
}
pub(super) fn size(b: &mut &[u8]) -> Option<usize> {
    get(b)?.try_into().ok()
}
fn bytes<'a>(b: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = size(b)?;
    b.split_off(..n)
}
fn field(out: &mut Vec<u8>, b: &[u8]) {
    put(out, b.len() as u64);
    out.extend(b);
}

/// Bound the allocation before inflating. Require a complete stream including
/// the checksum and reject trailing data, even if it follows a valid frame.
fn inflate(b: &[u8]) -> Option<Vec<u8>> {
    inflate_limit(b, CAP)
}
fn inflate_limit(mut b: &[u8], cap: usize) -> Option<Vec<u8>> {
    let n = size(&mut b)?;
    if n > cap {
        return None;
    }
    let mut out = vec![0; n + 1];
    let mut z = Decompress::new(true);
    if z.decompress(b, &mut out, FlushDecompress::Finish).ok()? != Status::StreamEnd
        || z.total_in() != b.len() as u64
        || z.total_out() != n as u64
    {
        return None;
    }
    out.truncate(n);
    Some(out)
}

/// Turn successive same-width rows into byte differences before DEFLATE.
/// The slot is chosen only by width. This predictor cannot duplicate a row
/// or amplify the input, and costs one extra length per row on JSON arrays.
fn predict(row: &mut [u8], previous: &mut [Vec<u8>], reverse: bool) {
    let index = row.len() % previous.len();
    let base = &mut previous[index];
    if base.len() == row.len() {
        for (x, old) in row.iter_mut().zip(base.iter_mut()) {
            if reverse {
                *x = x.wrapping_add(*old);
                *old = *x;
            } else {
                let new = *x;
                *x = x.wrapping_sub(*old);
                *old = new;
            }
        }
    } else {
        base.clear();
        base.extend_from_slice(row)
    }
}

fn json_rows(mut input: &[u8], reverse: bool, cap: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut previous = vec![Vec::new(); 128];
    while !input.is_empty() {
        let row = if reverse {
            bytes(&mut input)?
        } else {
            let n = input
                .windows(3)
                .position(|w| w == b"},{")
                .map_or(input.len(), |i| i + 2);
            put(&mut out, n as u64);
            input.split_off(..n)?
        };
        if row.is_empty() || row.len().checked_add(out.len())? > cap {
            return None;
        }
        let pos = out.len();
        out.extend_from_slice(row);
        predict(&mut out[pos..], &mut previous, reverse);
        if out.len() > CAP {
            return None;
        }
    }
    Some(out)
}

// The same row transform is offered as a separate HTTP content coding.
// The magic distinguishes it from a JSON answer or gzip on curl's stdout.
pub(super) const ROW_MAGIC: &[u8] = b"\xffBPR1";
pub(super) fn http_rows(body: &[u8]) -> Option<Vec<u8>> {
    if !body.windows(3).any(|w| w == b"},{") {
        return None;
    }
    let mut out = ROW_MAGIC.to_vec();
    out.extend(compressed(&json_rows(body, false, 1 << 20)?)?);
    Some(out)
}
pub(super) fn read_http_rows(packet: &[u8]) -> Option<Vec<u8>> {
    json_rows(
        &inflate_limit(packet.strip_prefix(ROW_MAGIC)?, 1 << 20)?,
        true,
        1 << 20,
    )
}

// Repeated fields produce long zero runs. Count those runs before DEFLATE
// so the compressor's 32 KiB window reaches further back in a large page.
fn zero_runs(mut b: &[u8], reverse: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(&x) = b.split_off_first() {
        if x != 0 {
            out.push(x);
        } else if reverse {
            let n = size(&mut b)?;
            if n == 0 || n > CAP - out.len() {
                return None;
            }
            out.resize(out.len() + n, 0);
        } else {
            let n = b.iter().take_while(|&&v| v == 0).count();
            b = &b[n..];
            out.push(0);
            put(&mut out, n as u64 + 1);
        }
        if out.len() > CAP {
            return None;
        }
    }
    Some(out)
}

fn compressed(body: &[u8]) -> Option<Vec<u8>> {
    compress_at(body, Compression::default())
}

fn compress_at(body: &[u8], level: Compression) -> Option<Vec<u8>> {
    let mut z = ZlibEncoder::new(Vec::new(), level);
    z.write_all(body).ok()?;
    let mut result = vec![];
    put(&mut result, body.len() as u64);
    result.extend(z.finish().ok()?);
    Some(result)
}

// UUIDs carry 16 bytes of binary data but interrupt the surrounding text
// dictionary. Only canonical spelling can be reconstructed without extra bits.
fn uuid_text(raw: &[u8]) -> Option<Vec<u8>> {
    let mut b = raw.get(57..)?;
    std::str::from_utf8(b).ok()?;
    let mut ids = Vec::new();
    let mut text = Vec::new();
    while !b.is_empty() {
        if b.len() >= 36 && b[8] == b'-' && b[13] == b'-' {
            if let Ok(id) = uuid::Uuid::try_parse_ascii(&b[..36]) {
                let mut buf = [0; 36];
                if id.hyphenated().encode_lower(&mut buf).as_bytes() == &b[..36] {
                    ids.extend_from_slice(id.as_bytes());
                    text.push(255);
                    b = &b[36..];
                    continue;
                }
            }
        }
        text.push(b[0]);
        b = &b[1..]
    }
    if ids.is_empty() {
        return None;
    }
    let mut out = raw[..57].to_vec();
    field(&mut out, &compress_at(&text, Compression::best())?);
    out.extend(ids);
    Some(out)
}
fn read_uuid_text(mut b: &[u8]) -> Option<Vec<u8>> {
    if b.first() != Some(&TAG_BLOB) {
        return None;
    }
    let mut out = b.split_off(..57)?.to_vec();
    let text = inflate_limit(bytes(&mut b)?, CAP - 57)?;
    let count = text.iter().filter(|&&x| x == 255).count();
    if b.len() != 16 * count || 57 + text.len() + count * 35 > CAP {
        return None;
    }
    for x in text {
        if x == 255 {
            let id = uuid::Uuid::from_slice(b.split_off(..16)?).ok()?;
            let mut buf = [0; 36];
            out.extend_from_slice(id.hyphenated().encode_lower(&mut buf).as_bytes());
        } else {
            out.push(x)
        }
    }
    Some(out)
}

// Small records recur beyond the most recent patch bases. A bounded
// move-to-front list is shared by whole records and another by live fields.
// References are always to earlier packets, never to a sibling in a batch.
#[derive(Default)]
struct Symbols(VecDeque<Vec<u8>>);
impl Symbols {
    fn index(&self, s: &[u8]) -> Option<u8> {
        self.0.iter().position(|v| s == v).map(|i| i as u8)
    }
    fn add(&mut self, b: &[u8]) {
        if b.len() > 256 {
            return;
        }
        if let Some(i) = self.index(b) {
            self.0.remove(i as usize);
        }
        self.0.push_front(b.to_vec());
        self.0.truncate(255);
    }
    fn fields(&self, mut b: &[u8], reverse: bool) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        for _ in 0..BATCH * 2 {
            if b.is_empty() {
                break;
            }
            if reverse {
                match *b.split_off_first()? {
                    255 => field(&mut out, bytes(&mut b)?),
                    i => field(&mut out, self.0.get(i as usize)?),
                }
            } else {
                let raw = bytes(&mut b)?;
                if let Some(i) = self.index(raw) {
                    out.push(i)
                } else {
                    out.push(255);
                    field(&mut out, raw)
                }
            }
        }
        b.is_empty().then_some(out)
    }
}

#[derive(Default)]
pub(super) struct History {
    serial: u64,
    writer: stream::Writer,
    reader: stream::Reader,
    epoch: Vec<u8>,
    symbols: Symbols,
    records: Symbols,
    used: usize,
    recent: VecDeque<(u8, Vec<u8>)>,
}
impl History {
    fn remember(&mut self, kind: u8, body: Vec<u8>) {
        self.serial += 1;
        if body.len() <= 256 {
            self.records.add(&body)
        }
        if kind == LIVE {
            let mut b = body.as_slice();
            while let Some(raw) = bytes(&mut b) {
                self.symbols.add(raw)
            }
        }
        while self.used + body.len() > CAP || self.recent.len() >= SLOTS {
            self.used -= self.recent.pop_back().unwrap().1.len();
        }
        self.used += body.len();
        self.recent.push_front((kind, body));
    }
    // Linear extrapolation for changing counters, timestamps and cursors.
    // Never trust the prediction: compare each byte and transmit corrections.
    fn predict(&self, kind: u8) -> Option<Vec<u8>> {
        let mut same = self.recent.iter().filter(|(k, _)| *k == kind);
        let a = &same.next()?.1;
        if a.len() > 2048 {
            return None;
        }
        let b = &same.find(|(_, b)| b.len() == a.len())?.1;
        Some(
            a.iter()
                .zip(b)
                .map(|(x, y)| x.wrapping_add(x.wrapping_sub(*y)))
                .collect(),
        )
    }
    fn choose(&self, kind: u8, body: &[u8]) -> (u8, Vec<u8>) {
        let mut best = (FULL, body.to_vec());
        if body.len() <= 256 {
            if let Some(i) = self.records.index(body) {
                return (SEEN, vec![i]);
            }
        }
        if kind == LIVE {
            if let Some(v) = self
                .symbols
                .fields(body, false)
                .filter(|v| v.len() < best.1.len())
            {
                best = (SYMBOLS, v)
            }
        }
        if let Some(pred) = self.predict(kind).filter(|v| v.len() == body.len()) {
            let mut changes = vec![];
            let mut last = 0;
            for (j, (a, b)) in body.iter().zip(pred).enumerate() {
                if *a != b {
                    put(&mut changes, (j - last) as u64);
                    changes.push(*a);
                    last = j + 1;
                }
                if changes.len() >= best.1.len() {
                    break;
                }
            }
            if changes.len() < best.1.len() {
                best = (PREDICT, changes)
            }
        }
        // Identical reads, stable version vectors and resending a chunk. Only
        // exact byte equality authorizes a reference, including binary data.
        for (i, (k, base)) in self.recent.iter().enumerate() {
            if *k != kind {
                continue;
            }
            if body == base {
                return (REF, vec![i as u8]);
            }
            if body.len() < 12 || base.len() < 12 {
                continue;
            }
            let prefix = body.iter().zip(base).take_while(|(x, y)| x == y).count();
            let suffix = body[prefix..]
                .iter()
                .rev()
                .zip(base[prefix..].iter().rev())
                .take_while(|(x, y)| x == y)
                .count();
            let middle = &body[prefix..body.len() - suffix];
            if middle.len() > 8
                && body.len() == base.len()
                && body.len() <= 16384
                && best.1.len() > 4
            {
                let mut changes = vec![i as u8];
                let mut last = 0;
                let start = prefix;
                let limit = best.1.len().min(96);
                for (j, &byte) in middle.iter().enumerate() {
                    let at = start + j;
                    if base[at] != byte {
                        put(&mut changes, (at - last) as u64);
                        changes.push(byte);
                        last = at + 1;
                        if changes.len() >= limit {
                            break;
                        }
                    }
                }
                if changes.len() < limit {
                    best = (SPARSE, changes)
                }
            }
            if middle.len() + 3 >= best.1.len() {
                continue;
            }
            let mut patch = vec![i as u8];
            put(&mut patch, prefix as u64);
            put(&mut patch, suffix as u64);
            if middle.len() + patch.len() < best.1.len() {
                patch.extend(middle);
                best = (PATCH, patch);
            }
        }
        if best.1.len() > 96 {
            let blob = kind == RAW && body.first() == Some(&TAG_BLOB) && body.len() >= 4096;
            // UUID extraction already compressed the text. Do at most one
            // level-nine pass, even if a previous reference is smaller.
            let candidate = if blob {
                match uuid_text(body) {
                    Some(z) => Some((UUID_TEXT, z)),
                    None => compress_at(body, Compression::best()).map(|z| (ZLIB, z)),
                }
            } else {
                compressed(body).map(|z| (ZLIB, z))
            };
            if let Some(shorter) = candidate.filter(|(_, z)| z.len() < best.1.len()) {
                best = shorter;
            }
            if kind == TABLE {
                if let Some(z) = zero_runs(body, false)
                    .and_then(|v| compress_at(&v, Compression::best()))
                    .filter(|z| z.len() < best.1.len())
                {
                    best = (ZERO_RUNS, z)
                }
            }
            if matches!(kind, REQUEST | REPLY)
                && body.len() >= 4096
                && body.windows(3).any(|w| w == b"},{")
            {
                if let Some(z) = json_rows(body, false, CAP)
                    .and_then(|v| compressed(&v))
                    .filter(|z| z.len() < best.1.len())
                {
                    best = (ROWS, z)
                }
            }
        }
        best
    }
    /// Drain an ordered prefix of what the writer already has, without a timer.
    pub(super) fn next(&mut self, ready: &mut [Vec<u8>]) -> (Vec<u8>, usize) {
        let n = ready.iter().take(BATCH).take_while(|b| is_live(b)).count();
        if n > 0 {
            if let Some(b) = self.live(&ready[..n]) {
                return (b, n);
            }
        }
        (self.encode(std::mem::take(&mut ready[0])), 1)
    }

    /// Single-frame fallback is byte-for-byte v2 if packing would grow it.
    /// Neither side advances the dictionary for a v2 message.
    fn encode(&mut self, b: Vec<u8>) -> Vec<u8> {
        if b.len() > CAP {
            return b;
        }
        let Some((kind, id, body)) = split(&b) else {
            return b;
        };
        self.wrap(kind, id, body, b.len()).unwrap_or(b)
    }
    fn wrap(&mut self, kind: u8, id: Option<u64>, body: Vec<u8>, limit: usize) -> Option<Vec<u8>> {
        if body.len() > CAP {
            return None;
        }
        let mut body = body;
        let mut epoch = None;
        if kind == FEED {
            let mut rest = &body[1..];
            let count = size(&mut rest)?.checked_sub(1)?;
            rest.split_off(..count)?;
            let end = body.len() - rest.len();
            if self.epoch == body[1..end] {
                body.splice(1..end, [0]);
            } else {
                epoch = Some(body[1..end].to_vec())
            }
        }
        let (mut coding, mut payload) = self.choose(kind, &body);
        let mut packet = vec![TAG];
        put(&mut packet, self.serial);
        let mode_at = packet.len();
        packet.push(kind | coding);
        if let Some(id) = id {
            put(&mut packet, id);
        }
        let room = limit.saturating_sub(packet.len()).min(payload.len());
        if matches!(kind, LIVE | FEED | REQUEST | REPLY)
            && room > 12
            && body.len() <= 65536
            && matches!(coding, FULL | ZLIB | PATCH)
        {
            let patch = coding == PATCH;
            let input = if patch { &payload } else { &body };
            let mut head = Vec::new();
            put(&mut head, input.len() as u64 * 2 + 1);
            if let Some((tag, data)) = self.writer.trial(input, room - head.len()) {
                payload.clear();
                put(&mut payload, tag as u64);
                payload.extend(data);
                coding = if patch { STREAM_PATCH } else { STREAM };
                packet[mode_at] = kind | coding;
            }
        }
        if packet.len() + payload.len() >= limit {
            return None;
        }
        packet.extend(payload);
        if let Some(ep) = epoch {
            self.epoch = ep
        }
        self.remember(kind, body);
        Some(packet)
    }
    /// Only adjacent, already queued live text messages can share a packet.
    /// The receiver reconstructs a separate delta for each (also empty text).
    fn live(&mut self, frames: &[Vec<u8>]) -> Option<Vec<u8>> {
        if frames.is_empty() || frames.len() > BATCH {
            return None;
        }
        let mut body = Vec::new();
        let mut limit = 0;
        for b in frames {
            let Frame::Json(v) = decode_frame(b)? else {
                return None;
            };
            if v.as_object()?.len() != 3 {
                return None;
            }
            field(&mut body, v["thread"].as_str()?.as_bytes());
            let text = v["text"].as_str()?;
            field(&mut body, text.as_bytes());
            limit += b.len();
        }
        self.wrap(LIVE, None, body, limit)
    }
    pub(super) fn decode(&mut self, mut b: &[u8]) -> Option<Vec<Frame>> {
        if b.split_off_first() != Some(&TAG) || get(&mut b)? != self.serial {
            return None;
        }
        let mode = *b.split_off_first()?;
        let kind = mode & 15;
        let id = if matches!(kind, REQUEST | REPLY) {
            get(&mut b)?
        } else {
            0
        };
        if b.len() > CAP {
            return None;
        }
        let streamed;
        let mut b = b;
        let mut coding = mode & 0xf0;
        if matches!(coding, STREAM | STREAM_PATCH) {
            let tag = size(&mut b)?;
            streamed = self.reader.read(tag, b, 65536)?;
            b = &streamed;
            coding = if coding == STREAM { FULL } else { PATCH };
        }
        let body = match coding {
            SEEN if b.len() == 1 => self.records.0.get(b[0] as usize)?.clone(),
            SYMBOLS if kind == LIVE => self.symbols.fields(b, true)?,
            PREDICT => {
                let mut out = self.predict(kind)?;
                let mut at = 0usize;
                while !b.is_empty() {
                    at = at.checked_add(size(&mut b)?)?;
                    *out.get_mut(at)? = *b.split_off_first()?;
                    at += 1;
                }
                out
            }
            UUID_TEXT if kind == RAW => read_uuid_text(b)?,
            FULL => b.to_vec(),
            ZLIB => inflate(b)?,
            ZERO_RUNS if kind == TABLE => zero_runs(&inflate(b)?, true)?,
            ROWS if matches!(kind, REQUEST | REPLY) => json_rows(&inflate(b)?, true, CAP)?,
            coding @ (REF | PATCH | SPARSE) => {
                let (k, base) = self.recent.get(*b.split_off_first()? as usize)?;
                if *k != kind {
                    return None;
                }
                if coding == SPARSE {
                    if b.is_empty() {
                        return None;
                    }
                    let mut out = base.clone();
                    let mut at = 0usize;
                    let target = &mut out[..];
                    while !b.is_empty() {
                        at = at.checked_add(size(&mut b)?)?;
                        *target.get_mut(at)? = *b.split_off_first()?;
                        at += 1;
                    }
                    out
                } else if coding == REF {
                    if !b.is_empty() {
                        return None;
                    }
                    base.clone()
                } else {
                    let (p, s) = (size(&mut b)?, size(&mut b)?);
                    let keep = p.checked_add(s)?;
                    if keep > base.len() || keep + b.len() > CAP {
                        return None;
                    }
                    [&base[..p], b, &base[base.len() - s..]].concat()
                }
            }
            _ => return None,
        };
        let mut expanded;
        let frames = if kind == FEED && body.get(1) == Some(&0) {
            if self.epoch.is_empty() {
                return None;
            }
            expanded = body.clone();
            expanded.splice(1..2, self.epoch.iter().copied());
            join(kind, id, &expanded)?
        } else {
            let frames = join(kind, id, &body)?;
            if kind == FEED {
                let mut rest = &body[1..];
                let count = size(&mut rest)?.checked_sub(1)?;
                rest.split_off(..count)?;
                self.epoch = body[1..body.len() - rest.len()].to_vec()
            }
            frames
        };
        self.remember(kind, body);
        Some(frames)
    }
}

fn is_live(b: &[u8]) -> bool {
    b.len() <= 256 && b.starts_with(b"\0{\"k\":\"live\",\"thread\":")
}

fn split(b: &[u8]) -> Option<(u8, Option<u64>, Vec<u8>)> {
    match *b.first()? {
        TAG_JSON | TAG_JSON_Z => {
            let Frame::Json(v) = decode_frame(b)? else {
                return None;
            };
            if v["k"] == "live_end" && v.as_object()?.len() == 2 {
                return Some((LIVE_END, None, v["thread"].as_str()?.as_bytes().to_vec()));
            }
            if v.as_object()?.len() != 4 {
                return None;
            }
            let kind = match v["k"].as_str()? {
                "req" if v["path"] == "/far/rpc" => REQUEST,
                "rep" if v["code"] == 200 => REPLY,
                _ => return None,
            };
            let body = v["body"].as_str()?.as_bytes();
            if body.len() > CAP {
                return None;
            }
            Some((kind, Some(v["id"].as_u64()?), body.to_owned()))
        }
        TAG_FAR_DELTA => {
            let Frame::FarDelta(d) = decode_frame(b)? else {
                return None;
            };
            if d.items.len() >= 64 {
                if let Some(body) = column_body(&d) {
                    return Some((TABLE, None, body));
                }
            }
            Some((FEED, None, feed_body(&d)?))
        }
        // Keep formats that v2 already compressed out of both the CPU and
        // dictionary budgets. The file offer operates before blob encoding.
        TAG_BLOB if looks_incompressible(b.get(57..)?) => None,
        TAG_BLOB_RPC if b.get(2)? & BLOB_RPC_FLAG_DEFLATE != 0 => None,
        TAG_OPS if b.get(9)? == &OPS_FLAG_DEFLATE => None,
        TAG_VRAW | TAG_VJSON | TAG_BLOB | TAG_BLOB_RPC | TAG_OPS | TAG_EXEC_STREAM => {
            Some((RAW, None, b.to_vec()))
        }
        _ => None,
    }
}
fn join(kind: u8, id: u64, mut body: &[u8]) -> Option<Vec<Frame>> {
    let f = match kind {
        RAW if matches!(
            *body.first()?,
            TAG_VRAW | TAG_VJSON | TAG_BLOB | TAG_BLOB_RPC | TAG_OPS | TAG_EXEC_STREAM
        ) =>
        {
            decode_frame(body)?
        }
        REQUEST | REPLY => {
            let text = std::str::from_utf8(body).ok()?;
            Frame::Json(if kind == REQUEST {
                json!({"k":"req","id":id,"path":"/far/rpc","body":text})
            } else {
                json!({"k":"rep","id":id,"code":200,"body":text})
            })
        }
        FEED => Frame::FarDelta(feed_page(body)?),
        TABLE => Frame::FarDelta(column_page(body)?),
        LIVE_END => Frame::Json(json!({"k":"live_end","thread":std::str::from_utf8(body).ok()?})),
        LIVE => {
            let mut out = vec![];
            while !body.is_empty() {
                if out.len() >= BATCH {
                    return None;
                }
                let thread = std::str::from_utf8(bytes(&mut body)?).ok()?;
                let text = std::str::from_utf8(bytes(&mut body)?).ok()?;
                if thread.len() + text.len() > 256 {
                    return None;
                }
                out.push(Frame::Json(json!({"k":"live","thread":thread,"text":text})));
            }
            return (!out.is_empty()).then_some(out);
        }
        _ => return None,
    };
    Some(vec![f])
}

// The stable CBOR dictionary encodes field names. Gaps are relative to the
// preceding event number (private log lines need not be contiguous).
// Large pages keep one value stream per frozen field tag. This separates
// changing IDs and timestamps from the more slowly changing strings. Rows
// carry their field order explicitly. Unknown schemas use the row format.
const COLUMNS: usize = cbor::PACK_KEYS.len();

#[derive(Default)]
struct Column {
    bytes: Vec<u8>,
    plain: Vec<u8>,
    previous: Vec<Vec<u8>>,
}
impl Column {
    fn predict(&mut self, raw: &mut [u8], reverse: bool) {
        if self.previous.is_empty() {
            self.previous.resize_with(128, Vec::new);
        }
        predict(raw, &mut self.previous, reverse)
    }
}

// Adjacent rows can preserve a long common tail even when the length
// changes. Store each changed middle with the two retained byte counts.
fn adjacent(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut last = &[][..];
    let mut out = vec![];
    while !data.is_empty() {
        let row = bytes(&mut data)?;
        let p = row.iter().zip(last).take_while(|(a, b)| a == b).count();
        let s = row[p..]
            .iter()
            .rev()
            .zip(last[p..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        put(&mut out, p as u64);
        put(&mut out, s as u64);
        field(&mut out, &row[p..row.len() - s]);
        if out.len() > CAP {
            return None;
        }
        last = row;
    }
    Some(out)
}

fn restore_adjacent(data: &mut &[u8], base: &[u8], limit: usize) -> Option<Vec<u8>> {
    let p = size(data)?;
    let s = size(data)?;
    let keep = p.checked_add(s)?;
    let mid = bytes(data)?;
    if keep > base.len() || keep + mid.len() > limit {
        return None;
    }
    Some([&base[..p], mid, &base[base.len() - s..]].concat())
}

fn column_body(d: &DeltaFrame) -> Option<Vec<u8>> {
    let mut out = feed_header(d)?;
    let mut columns: [Column; COLUMNS] = std::array::from_fn(|_| Column::default());
    let mut prev = d.since_seq;
    let mut budget = super::farprefetch::MAX_DELTA_DECODED;
    let mut left = CAP;
    let mut rows = Vec::new();
    for item in &d.items {
        let map = item.c.as_object()?;
        budget = budget.checked_sub(item.c.to_string().len() + 32)?;
        put(&mut rows, item.n.checked_sub(prev)?);
        prev = item.n;
        rows.push(map.len().try_into().ok()?);
        for (key, value) in map {
            let tag = cbor::PACK_KEYS.iter().position(|&k| k == key)?;
            rows.push(tag as u8);
            let mut raw = cbor::encode_pack1(value);
            left = left.checked_sub(raw.len())?;
            if cbor::decode(&raw).ok()?.to_string() != value.to_string() {
                return None;
            }
            let col = &mut columns[tag];
            field(&mut col.plain, &raw);
            col.predict(&mut raw, false);
            field(&mut col.bytes, &raw);
        }
    }
    field(&mut out, &rows);
    // Select a transform on observed bytes for each column. Arbitrary
    // strings normally compress better without any arithmetic prediction.
    for column in columns {
        let score = |b: &[u8]| -> Option<usize> {
            Some(compress_at(&zero_runs(b, false)?, Compression::best())?.len())
        };
        let (mut mode, mut data) = (0, column.bytes);
        if data.len() >= 128 {
            let mut cost = score(&data)?;
            let edits = adjacent(&column.plain);
            let raw = score(&column.plain)?;
            if raw < cost {
                mode = 1;
                data = column.plain;
                cost = raw
            }
            if let Some(v) = edits {
                if score(&v)? < cost {
                    mode = 2;
                    data = v
                }
            }
        }
        put(&mut out, (data.len() as u64) * 4 + mode as u64);
        out.extend(data);
    }
    (out.len() <= CAP).then_some(out)
}

fn column_page(mut b: &[u8]) -> Option<DeltaFrame> {
    let mut d = read_header(&mut b)?;
    let mut rows = bytes(&mut b)?;
    let mut values = [&[][..]; COLUMNS];
    let mut columns: [Column; COLUMNS] = std::array::from_fn(|_| Column::default());
    let mut modes = [0usize; COLUMNS];
    let mut bases: [Vec<u8>; COLUMNS] = std::array::from_fn(|_| vec![]);
    let mut left = CAP;
    for (i, stream) in values.iter_mut().enumerate() {
        let len = size(&mut b)?;
        modes[i] = len & 3;
        if modes[i] > 2 {
            return None;
        }
        *stream = b.split_off(..len >> 2)?;
    }
    if !b.is_empty() {
        return None;
    }
    let mut prev = d.since_seq;
    let mut budget = super::farprefetch::MAX_DELTA_DECODED;
    while !rows.is_empty() {
        let n = prev.checked_add(get(&mut rows)?)?;
        let count = *rows.split_off_first()? as usize;
        let mut map = serde_json::Map::new();
        for &tag in rows.split_off(..count)? {
            let tag = tag as usize;
            let name = cbor::PACK_KEYS.get(tag)?;
            let raw = if modes[tag] == 2 {
                bases[tag] = restore_adjacent(&mut values[tag], &bases[tag], left)?;
                &bases[tag]
            } else {
                let mut row = bytes(&mut values[tag])?.to_vec();
                if modes[tag] == 0 {
                    columns[tag].predict(&mut row, true)
                }
                bases[tag] = row;
                &bases[tag]
            };
            left = left.checked_sub(raw.len())?;
            if map
                .insert(name.to_string(), cbor::decode(raw).ok()?)
                .is_some()
            {
                return None;
            }
        }
        let c = Value::Object(map);
        budget = budget.checked_sub(c.to_string().len() + 32)?;
        d.items.push(Item { n, c });
        prev = n;
    }
    values.iter().all(|v| v.is_empty()).then_some(d)
}

fn feed_header(d: &DeltaFrame) -> Option<Vec<u8>> {
    let mut out = vec![d.flags & !super::farprefetch::DELTA_FLAG_DEFLATE];
    // A literal UTF-8 epoch can never start with ff. Preserve every
    // noncanonical spelling (including uppercase hex) as a literal.
    if let Some(hex) = d.epoch.strip_prefix("sha256=").filter(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    }) {
        put(&mut out, 34);
        out.push(0xff);
        out.extend(hex::decode(hex).ok()?);
    } else {
        put(&mut out, d.epoch.len() as u64 + 1);
        out.extend(d.epoch.as_bytes());
    }
    put(&mut out, d.since_seq);
    if d.flags & super::farprefetch::DELTA_FLAG_REQ != 0 {
        put(&mut out, d.to_seq);
    } else {
        put(&mut out, d.to_seq.checked_sub(d.since_seq)?);
    }
    Some(out)
}

fn feed_body(d: &DeltaFrame) -> Option<Vec<u8>> {
    let mut out = feed_header(d)?;
    let mut prev = d.since_seq;
    let mut previous = vec![Vec::new(); 128];
    let mut budget = super::farprefetch::MAX_DELTA_DECODED;
    for it in &d.items {
        put(&mut out, it.n.checked_sub(prev)?);
        prev = it.n;
        let mut c = cbor::encode_pack1(&it.c);
        let original = it.c.to_string();
        budget = budget.checked_sub(original.len() + 32)?;
        // v2 can carry events beyond the smaller CBOR size/depth/node caps.
        if cbor::decode(&c).ok()?.to_string() != original {
            return None;
        }
        predict(&mut c, &mut previous, false);
        field(&mut out, &c);
        if out.len() > CAP {
            return None;
        }
    }
    Some(out)
}
fn read_header(b: &mut &[u8]) -> Option<DeltaFrame> {
    let flags = *b.split_off_first()?;
    let length = size(b)?.checked_sub(1)?;
    let epoch = match b.split_off(..length)? {
        [0xff, hash @ ..] if hash.len() == 32 => format!("sha256={}", hex::encode(hash)),
        raw if raw.len() <= 256 => std::str::from_utf8(raw).ok()?.to_owned(),
        _ => return None,
    };
    let since_seq = get(b)?;
    let to_seq = if flags & super::farprefetch::DELTA_FLAG_REQ != 0 {
        get(b)?
    } else {
        since_seq.checked_add(get(b)?)?
    };
    Some(DeltaFrame {
        flags,
        since_seq,
        to_seq,
        epoch,
        items: vec![],
    })
}

fn feed_page(mut b: &[u8]) -> Option<DeltaFrame> {
    let mut d = read_header(&mut b)?;
    let mut prev = d.since_seq;
    let mut previous = vec![Vec::new(); 128];
    let mut budget = super::farprefetch::MAX_DELTA_DECODED;
    while !b.is_empty() {
        let n = prev.checked_add(get(&mut b)?)?;
        let mut raw = bytes(&mut b)?.to_vec();
        predict(&mut raw, &mut previous, true);
        let c = cbor::decode(&raw).ok()?;
        budget = budget.checked_sub(c.to_string().len() + 32)?;
        d.items.push(Item { n, c });
        prev = n;
    }
    Some(d)
}

/// The last four completed uploads to this peer, weak so eviction from the
/// content cache also evicts the offer. A request pins the exact bytes it
/// advertised until that reply is decoded, even across cache eviction.
#[derive(Default)]
pub(super) struct Uploads(VecDeque<(String, std::sync::Weak<Vec<u8>>)>);
pub(super) type Held = Vec<(String, std::sync::Arc<Vec<u8>>)>;
impl Uploads {
    pub(super) fn completed(&mut self, hash: String, data: &std::sync::Arc<Vec<u8>>) {
        self.0.retain(|(h, _)| h != &hash);
        self.0.push_front((hash, std::sync::Arc::downgrade(data)));
        self.0.truncate(4);
    }
    pub(super) fn bases(&self) -> Held {
        self.0
            .iter()
            .filter_map(|(k, w)| Some((k.clone(), w.upgrade()?)))
            .collect()
    }
    pub(super) fn offer(&self, meta: &mut Value) -> Held {
        if meta["m"] != "files.get" || meta["p"]["at"] != 0 {
            return vec![];
        }
        let held: Held = self
            .0
            .iter()
            .filter_map(|(h, weak)| Some((h.clone(), weak.upgrade()?)))
            .collect();
        if !held.is_empty() {
            meta["keptSha"] = json!(held.iter().map(|(h, _)| h).collect::<Vec<_>>())
        }
        held
    }
}

/// The normal permission checks and file read always precede this decision.
pub(super) fn file_reply<'a>(req: &Value, meta: &mut Value, data: &'a [u8]) -> &'a [u8] {
    if req["m"] == "files.get"
        && meta["ok"] == true
        && meta["at"] == 0
        && meta["size"] == data.len()
        && data.len() >= 512
    {
        if let Some(hashes) = req["keptSha"].as_array() {
            let sha = super::farblob::sha256_hex(data);
            if hashes.iter().take(4).any(|x| x.as_str() == Some(&sha)) {
                meta["reuseSha"] = json!(sha);
                return &[];
            }
        }
    }
    data
}

pub(super) fn restore_file(
    held: &[(String, std::sync::Arc<Vec<u8>>)],
    meta: &mut Value,
    body: Vec<u8>,
) -> Option<Vec<u8>> {
    let Some(reuse) = meta.get("reuseSha") else {
        return Some(body);
    };
    let (sha, bytes) = held.iter().find(|(h, _)| reuse.as_str() == Some(h))?;
    if meta["at"] != 0
        || meta["size"] != bytes.len()
        || !body.is_empty()
        || super::farblob::sha256_hex(bytes) != *sha
    {
        return None;
    }
    meta.as_object_mut()?.remove("reuseSha");
    Some(bytes.as_ref().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn reply(id: u64, body: &str) -> Vec<u8> {
        encode_json(&json!({"k":"rep","id":id,"code":200,"body":body}))
    }

    #[test]
    fn compressed_uploads_bypass_the_writer_and_its_history() {
        let mut tx = History::default();
        for signature in [
            &b"\x89PNG"[..],
            b"\xff\xd8\xff",
            b"%PDF",
            b"PK\x03\x04",
            b"\0\0\0\x20ftyp",
        ] {
            let mut file = signature.to_vec();
            file.resize(8192, 0);
            let wire = encode_blob(1, [0; 32], 0, file.len() as u64, &file);
            assert!(split(&wire).is_none());
            assert_eq!(tx.encode(wire.clone()), wire);
            assert_eq!(tx.serial, 0);
        }
    }

    #[test]
    fn only_a_current_v2_hello_can_negotiate_pack() {
        let mut hello =
            json!({"k":"hello","proto":{"min":1,"max":2},"features":["peerwsV2","farDelta"]});
        assert!(!offered(&hello));
        hello["features"] = json!(crate::net::peerver::PEER_FEATURES);
        assert!(offered(&hello));
        assert_eq!(
            History::default().encode(encode_json(&hello)),
            encode_json(&hello)
        );
        for bad in [
            json!(null),
            json!({"min":1,"max":1}),
            json!({"min":3,"max":4}),
        ] {
            hello["proto"] = bad;
            assert!(!offered(&hello));
        }
    }

    #[test]
    fn lost_duplicate_and_reconnected_references_fail_closed() {
        let (mut tx, mut rx) = (History::default(), History::default());
        let body = "one exact reply including 🧰 and a zero \0".repeat(8);
        let first = tx.encode(reply(1, &body));
        // An isolated v2 reply can already be smaller than pack1. Prime with a
        // short response which the v2 encoder leaves uncompressed.
        let short = "immutable result";
        let seed = tx.encode(reply(2, short));
        if first[0] == TAG {
            rx.decode(&first).unwrap();
        }
        assert!(rx.decode(&seed).is_some());
        let lost = tx.encode(reply(3, short));
        let later = tx.encode(reply(4, short));
        assert!(rx.decode(&later).is_none());
        assert_eq!(
            rx.decode(&lost).unwrap(),
            vec![decode_frame(&reply(3, short)).unwrap()]
        );
        assert!(rx.decode(&lost).is_none());
        assert!(History::default().decode(&later).is_none());
        let full = History::default().encode(reply(4, short));
        assert_eq!(
            History::default().decode(&full).unwrap(),
            vec![decode_frame(&reply(4, short)).unwrap()]
        );
    }

    #[test]
    fn bounded_history_replays_ids_binary_and_ordered_live_batches() {
        let (mut tx, mut rx) = (History::default(), History::default());
        for n in 0..256 {
            let text = format!("prefix {n} 日本語 — suffix");
            let mut batch = vec![
                encode_json(&json!({"k":"live","thread":"t1","text":text})),
                encode_json(&json!({"k":"live","thread":"t2","text":"\n\0"})),
                encode_json(&json!({"k":"live_end","thread":"t1"})),
                reply(u64::MAX - n, &text),
                encode_ops(n, text.as_bytes()),
                encode_exec_stream(n, EXEC_STDOUT, n, &[0, 1, 255, 2]),
                encode_vraw(n, &[0; 120]),
                encode_vjson(n, &json!({"k":text})),
            ];
            let want: Vec<_> = batch.iter().map(|b| decode_frame(b).unwrap()).collect();
            let mut got = vec![];
            let mut at = 0;
            while at < batch.len() {
                let (packet, taken) = tx.next(&mut batch[at..]);
                if at == 0 {
                    assert_eq!(taken, 2);
                }
                if packet[0] == TAG {
                    got.extend(rx.decode(&packet).unwrap())
                } else {
                    got.push(decode_frame(&packet).unwrap())
                }
                at += taken;
            }
            assert_eq!(got, want);
            assert!(rx.used <= CAP && rx.recent.len() <= SLOTS);
        }
    }

    #[test]
    fn rows_limit_is_checked_before_inflate() {
        let mut forged = ROW_MAGIC.to_vec();
        forged.extend(compressed(&vec![0; (1 << 20) + 1]).unwrap());
        assert!(read_http_rows(&forged).is_none());
        assert!(http_rows(&[b"[{},{}".as_slice(), &vec![0; 1 << 20]].concat()).is_none());
    }

    #[test]
    fn predicted_zero_runs_are_bounded() {
        let raw = [vec![0; 33000], vec![5, 0, 1, 0, 0, 255]].concat();
        let reduced = zero_runs(&raw, false).unwrap();
        assert_eq!(zero_runs(&reduced, true).unwrap(), raw);
        for run in [0, CAP as u64, u64::MAX] {
            let mut bad = vec![8, 0];
            put(&mut bad, run);
            assert!(zero_runs(&bad, true).is_none());
        }
        assert!(zero_runs(&[0], true).is_none());
    }

    #[test]
    fn invalid_patch_and_truncated_inflate_do_not_advance_the_cursor() {
        let mut rx = History::default();
        for b in [
            vec![TAG, 0, REF | REPLY, 1, 0],
            vec![TAG, 0, 0xff],
            vec![TAG, 0, PATCH | RAW, 0, 255],
            vec![TAG, 0, LIVE, 2, b'a'],
            vec![TAG, 0, FEED, 0],
            vec![255; 32],
        ] {
            assert!(rx.decode(&b).is_none());
        }
        let mut tx = History::default();
        let mut valid = tx.encode(encode_vraw(0, &[42; 4000]));
        assert_eq!(valid[2], ZLIB | RAW);
        for n in 0..valid.len() {
            assert!(rx.decode(&valid[..n]).is_none());
        }
        valid.push(0);
        assert!(rx.decode(&valid).is_none());
        valid.pop();
        assert!(rx.decode(&valid).is_some());
        let mut bomb = vec![TAG, 1, ZLIB | RAW];
        put(&mut bomb, (CAP + 1) as u64);
        assert!(rx.decode(&bomb).is_none());
        let mut bad = vec![TAG, 1, PATCH | RAW, 0];
        put(&mut bad, u64::MAX);
        put(&mut bad, 2);
        assert!(rx.decode(&bad).is_none());
        assert_eq!(rx.serial, 1);
    }

    #[test]
    fn epoch_digest_and_literal_forms_do_not_alias() {
        for epoch in [
            "".into(),
            "v3/ö".into(),
            format!("sha256={}", "ab".repeat(32)),
            format!("sha256={}", "AB".repeat(32)),
        ] {
            let request = super::super::farprefetch::encode_delta_req(1842, &epoch);
            let Frame::FarDelta(d) = decode_frame(&request).unwrap() else {
                panic!()
            };
            assert_eq!(feed_page(&feed_body(&d).unwrap()).unwrap(), d);
            assert_eq!(d.epoch, epoch);
        }
    }

    #[test]
    fn private_gaps_and_large_numbers_are_exact() {
        let page = DeltaFrame {
            flags: 2,
            epoch: "peer-1".into(),
            since_seq: 124,
            to_seq: u64::MAX,
            items: vec![
                Item {
                    n: 130,
                    c: json!({"$":"MessagePosted","text":"é","at":4294967296u64}),
                },
                Item {
                    n: u64::MAX,
                    c: serde_json::from_str(r#"{"v":1.2300,"big":18446744073709551616}"#).unwrap(),
                },
            ],
        };
        let copy = feed_page(&feed_body(&page).unwrap()).unwrap();
        assert_eq!(page, copy);
        assert_eq!(page.items[1].c.to_string(), copy.items[1].c.to_string());
    }

    #[test]
    fn variable_insertions_preserve_transcript_tail() {
        let (mut tx, mut rx) = (History::default(), History::default());
        let mut text = "history".repeat(30);
        for (i, line) in [
            "test",
            "a longer line",
            "with a unicode suffix こんにちは",
            "other data",
        ]
        .iter()
        .enumerate()
        {
            text.push_str(line);
            let raw = reply(i as u64, &format!("{} END", text));
            let packet = tx.encode(raw.clone());
            assert_eq!(
                rx.decode(&packet).unwrap(),
                vec![decode_frame(&raw).unwrap()]
            );
        }
    }

    #[test]
    fn field_columns_preserve_order_and_reject_incomplete_pages() {
        let mut page = DeltaFrame {
            flags: 2, epoch: "epoch".into(), since_seq: 23, to_seq: 400,
            items: (0..100).map(|i| Item { n: i * 3 + 24, c: if i % 2 == 0 {
                json!({"id":i,"at":1234+i,"title":"日本語","result":{"v":[null, {"ok":true}]}})
            } else {
                json!({"at":i,"id":"thread","text":format!("row {i}")})
            }}).collect(),
        };
        let mut body = column_body(&page).unwrap();
        let restored = column_page(&body).unwrap();
        assert_eq!(restored, page);
        for (left, right) in page.items.iter().zip(&restored.items) {
            assert_eq!(left.c.to_string(), right.c.to_string());
        }
        for end in [0, 3, body.len() / 2, body.len() - 1] {
            assert!(column_page(&body[..end]).is_none());
        }
        body.push(0);
        assert!(column_page(&body).is_none());
        page.items[4].c["new_field"] = json!(1);
        assert!(column_body(&page).is_none());
        assert_eq!(feed_page(&feed_body(&page).unwrap()).unwrap(), page);
    }

    #[test]
    fn a_file_offer_pins_bytes_and_rejects_mismatches() {
        let mut uploads = Uploads::default();
        let bytes = Arc::new(vec![1; 2000]);
        let sha = crate::net::farblob::sha256_hex(&bytes);
        uploads.completed(sha.clone(), &bytes);
        let mut req = json!({"m":"files.get","p":{"at":0}});
        let mut meta = json!({"ok":true,"size":bytes.len(),"at":0});
        assert_eq!(file_reply(&req, &mut meta, &bytes), bytes.as_slice());
        let held = uploads.offer(&mut req);
        assert_eq!(file_reply(&req, &mut meta, &[2; 2000]), [2; 2000]);
        assert!(file_reply(&req, &mut meta, &bytes).is_empty());
        drop(bytes);
        assert!(restore_file(&[], &mut meta, vec![]).is_none());
        assert!(restore_file(&held, &mut meta, vec![0]).is_none());
        assert_eq!(
            restore_file(&held, &mut meta, vec![]).unwrap(),
            vec![1; 2000]
        );
        drop(held);
        assert!(uploads.offer(&mut req).is_empty());
    }
}

#[cfg(test)]
pub(super) fn observe(packet: &[u8], stats: &super::quiet::Memo) {
    use std::sync::atomic::Ordering::Relaxed;
    let mut b = &packet[1..];
    if get(&mut b).is_none() {
        return;
    }
    if let Some(mode) = b.first() {
        if mode & 15 == TABLE {
            stats.tables.fetch_add(1, Relaxed);
        }
        if matches!(mode & 240, STREAM | STREAM_PATCH) {
            b = &b[1..];
            if matches!(mode & 15, REQUEST | REPLY) {
                let _ = get(&mut b);
            }
            if size(&mut b).is_some_and(|n| n & 1 == 0) {
                stats.streams.fetch_add(1, Relaxed);
            }
        }
    }
}
