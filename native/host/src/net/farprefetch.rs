//! Binary incremental `since_seq` delta streaming (`TAG_FAR_DELTA = 0x07`) and smart hot-thread
//! prefetching for cross-machine `/far/ws` v2 sync.
//!
//! Eliminates:
//! 1. Double-JSON-escaped `{"k":"req","path":"/far/push","body":"..."}` framing on live pushes.
//! 2. Serial `/far/log` round-trips and 300s reconnect catch-up stalls (replaced by 1-RTT pipelined
//!    `since_seq` binary delta streaming triggered on `/far/ws` handshake or gap).
//! 3. Cold disk reads on remote thread switches (hot threads are pre-warmed in `FarStore`'s
//!    read-through LRU page cache and instantly invalidated + re-warmed on peer push events).
//!
//! Wire layout of `TAG_FAR_DELTA` (after the 1-byte `0x07` frame tag):
//!   `[flags: u8][since_seq: u64 BE][to_seq: u64 BE][epoch_len: u16 BE][epoch: UTF-8][payload]`
//! - `flags & 0x01` (`DELTA_FLAG_DEFLATE`): payload is raw-DEFLATE compressed (bounded by `MAX_DELTA_DECODED`).
//! - `flags & 0x02` (`DELTA_FLAG_MORE`): more pipelined batches follow in this stream.
//! - `flags & 0x04` (`DELTA_FLAG_REQ`): mirror -> owner request for shared deltas after `since_seq`.
//! - `flags & 0x08` (`DELTA_FLAG_ACK`): mirror -> owner acknowledgement up to `to_seq`.
use super::{
    far::Item,
    farstore::{epoch_changed, FarStore},
    farsync::FarSync,
    feed,
};
use crate::hub::Hub;
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::Notify;

/// `/far/ws` v2 binary frame tag for incremental `since_seq` thread/log delta streaming.
pub const TAG_FAR_DELTA: u8 = 0x07;

pub const DELTA_FLAG_DEFLATE: u8 = 0x01;
pub const DELTA_FLAG_MORE: u8 = 0x02;
pub const DELTA_FLAG_REQ: u8 = 0x04;
pub const DELTA_FLAG_ACK: u8 = 0x08;

/// Decompression bomb guard matching `peerws::MAX_DECODED` (16 MiB).
pub const MAX_DELTA_DECODED: usize = 16 << 20;
const COMPRESS_MIN: usize = 256;
const MAX_EPOCH_LEN: usize = 256;
const DELTA_HEADER_LEN: usize = 1 + 8 + 8 + 2; // flags + since_seq + to_seq + epoch_len

/// Target uncompressed batch size per binary delta frame (1 MiB raw -> ~100-150 KiB deflated).
pub const DELTA_BATCH_CHARS: usize = 1 << 20;
/// Maximum pipelined delta frames streamed in one burst per sync request.
pub const MAX_STREAM_PAGES: usize = 64;
/// Number of hottest remote threads per linked machine pre-warmed into `FarStore`'s read-through cache.
pub const HOT_PREFETCH_THREADS: usize = 16;
/// Maximum touched threads re-warmed immediately after a peer push event.
const PUSH_REWARM_MAX: usize = 4;
/// Minimum interval between full hot-set prefetch sweeps per link.
const WARM_COOLDOWN: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq)]
pub struct DeltaFrame {
    pub flags: u8,
    pub since_seq: u64,
    pub to_seq: u64,
    pub epoch: String,
    pub items: Vec<Item>,
}

impl DeltaFrame {
    pub fn is_req(&self) -> bool {
        (self.flags & DELTA_FLAG_REQ) != 0
    }
    pub fn is_ack(&self) -> bool {
        (self.flags & DELTA_FLAG_ACK) != 0
    }
    pub fn has_more(&self) -> bool {
        (self.flags & DELTA_FLAG_MORE) != 0
    }
}

#[derive(serde::Serialize)]
struct WireItemRef<'a> {
    n: u64,
    c: &'a Value,
}

#[derive(serde::Deserialize)]
struct WireItemOwned {
    #[serde(default)]
    n: u64,
    #[serde(default)]
    c: Value,
}

/// Encode a `DeltaFrame` into a complete `/far/ws` binary message (leading `TAG_FAR_DELTA` byte included).
pub fn encode_delta(frame: &DeltaFrame) -> Vec<u8> {
    let ep_bytes = frame.epoch.as_bytes();
    let ep_len = ep_bytes.len().min(MAX_EPOCH_LEN);
    let mut flags = frame.flags & !DELTA_FLAG_DEFLATE;

    let payload: Vec<u8> = if frame.items.is_empty() {
        Vec::new()
    } else {
        let arr: Vec<WireItemRef<'_>> = frame
            .items
            .iter()
            .map(|it| WireItemRef { n: it.n, c: &it.c })
            .collect();
        let raw = serde_json::to_vec(&arr).unwrap_or_default();
        if raw.len() > COMPRESS_MIN {
            let mut enc = DeflateEncoder::new(Vec::with_capacity(raw.len() / 2 + 16), Compression::fast());
            if enc.write_all(&raw).is_ok() {
                if let Ok(z) = enc.finish() {
                    if z.len() < raw.len() {
                        flags |= DELTA_FLAG_DEFLATE;
                        z
                    } else {
                        raw
                    }
                } else {
                    raw
                }
            } else {
                raw
            }
        } else {
            raw
        }
    };

    let mut out = Vec::with_capacity(1 + DELTA_HEADER_LEN + ep_len + payload.len());
    out.push(TAG_FAR_DELTA);
    out.push(flags);
    out.extend_from_slice(&frame.since_seq.to_be_bytes());
    out.extend_from_slice(&frame.to_seq.to_be_bytes());
    out.extend_from_slice(&(ep_len as u16).to_be_bytes());
    out.extend_from_slice(&ep_bytes[..ep_len]);
    out.extend_from_slice(&payload);
    out
}

/// Encode a compact `DELTA_FLAG_REQ` frame asking the owner to stream all shared deltas after `since_seq`.
pub fn encode_delta_req(since_seq: u64, epoch: &str) -> Vec<u8> {
    encode_delta(&DeltaFrame {
        flags: DELTA_FLAG_REQ,
        since_seq,
        to_seq: 0,
        epoch: epoch.to_string(),
        items: vec![],
    })
}

/// Encode a compact `DELTA_FLAG_ACK` frame acknowledging receipt through `head_seq`.
pub fn encode_delta_ack(head_seq: u64, epoch: &str) -> Vec<u8> {
    encode_delta(&DeltaFrame {
        flags: DELTA_FLAG_ACK,
        since_seq: head_seq,
        to_seq: head_seq,
        epoch: epoch.to_string(),
        items: vec![],
    })
}

/// Decode a `TAG_FAR_DELTA` frame body (bytes *after* the leading `TAG_FAR_DELTA` byte).
/// Rejects truncated headers, oversized epochs, decompression bombs (> `MAX_DELTA_DECODED`), and malformed payloads.
pub fn decode_delta(body: &[u8]) -> Option<DeltaFrame> {
    if body.len() < DELTA_HEADER_LEN {
        return None;
    }
    let flags = body[0];
    let since_seq = u64::from_be_bytes(body[1..9].try_into().ok()?);
    let to_seq = u64::from_be_bytes(body[9..17].try_into().ok()?);
    let ep_len = u16::from_be_bytes(body[17..19].try_into().ok()?) as usize;
    if ep_len > MAX_EPOCH_LEN || body.len() < DELTA_HEADER_LEN + ep_len {
        return None;
    }
    let epoch = std::str::from_utf8(&body[DELTA_HEADER_LEN..DELTA_HEADER_LEN + ep_len])
        .ok()?
        .to_string();
    let rest = &body[DELTA_HEADER_LEN + ep_len..];

    let items = if rest.is_empty() {
        Vec::new()
    } else {
        let raw = if (flags & DELTA_FLAG_DEFLATE) != 0 {
            let mut dec = DeflateDecoder::new(rest);
            let mut out = Vec::new();
            let mut limited = (&mut dec).take((MAX_DELTA_DECODED + 1) as u64);
            limited.read_to_end(&mut out).ok()?;
            if out.len() > MAX_DELTA_DECODED {
                return None;
            }
            out
        } else {
            if rest.len() > MAX_DELTA_DECODED {
                return None;
            }
            rest.to_vec()
        };
        let vals: Vec<WireItemOwned> = serde_json::from_slice(&raw).ok()?;
        vals.into_iter().map(|w| Item { n: w.n, c: w.c }).collect()
    };

    Some(DeltaFrame {
        flags,
        since_seq,
        to_seq,
        epoch,
        items,
    })
}

// ----- Per-link sync completion & prefetch coordination -----

type LinkKey = (PathBuf, String);

#[derive(Default)]
struct SyncState {
    /// Notified whenever a delta batch completes (no `MORE`) for `(home, link)`.
    done: HashMap<LinkKey, Arc<Notify>>,
    /// Last acked `(epoch, to_seq)` reported by peer `(home, link)` for outbound binary pushes.
    acked: HashMap<LinkKey, (String, u64, Arc<Notify>)>,
    /// Last full hot-set warm timestamp per `(home, link)`.
    last_warm: HashMap<LinkKey, Instant>,
}

fn state() -> &'static Mutex<SyncState> {
    static S: OnceLock<Mutex<SyncState>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn done_notify(home: &Path, link: &str) -> Arc<Notify> {
    state()
        .lock()
        .unwrap()
        .done
        .entry((home.to_path_buf(), link.to_string()))
        .or_insert_with(|| Arc::new(Notify::new()))
        .clone()
}

fn ack_slot(home: &Path, link: &str) -> (String, u64, Arc<Notify>) {
    state()
        .lock()
        .unwrap()
        .acked
        .entry((home.to_path_buf(), link.to_string()))
        .or_insert_with(|| (String::new(), 0, Arc::new(Notify::new())))
        .clone()
}

/// Whether `(home, link)` has an open `/far/ws` socket and the peer advertised `farDelta`.
pub fn supports_delta(home: &Path, link: &str) -> bool {
    super::peerws::connected(home, link) && super::peerver::has_feature(home, link, "farDelta")
}

/// Send an immediate `since_seq` binary delta sync request over `/far/ws` (non-blocking).
/// Called on `/far/ws` handshake when the peer advertises `farDelta`, or when a gap is detected.
pub fn request_sync_now(home: &Path, store: &FarStore, link: &str) -> bool {
    if !supports_delta(home, link) {
        return false;
    }
    let since = store.head(link);
    let epoch = store.epoch(link);
    super::peerws::send_raw(home, link, encode_delta_req(since, &epoch))
}

/// Request incremental `since_seq` delta sync over `/far/ws` and wait until the owner finishes streaming
/// (or `timeout` elapses). Returns `true` if caught up cleanly, `false` to let caller fall back to `/far/log`.
pub async fn pull_delta(home: &Path, store: &FarStore, link: &str, timeout: Duration) -> bool {
    if !supports_delta(home, link) {
        return false;
    }
    let notify = done_notify(home, link);
    let notified = notify.notified();
    if !request_sync_now(home, store, link) {
        return false;
    }
    tokio::time::timeout(timeout, notified).await.is_ok()
}

/// Push a live commit batch as a binary `TAG_FAR_DELTA` frame over `/far/ws` and await the peer's
/// compact `DELTA_FLAG_ACK` (zero double-JSON escaping). Returns `None` if peer does not support
/// `farDelta` or socket drops so `outbox.rs` falls back cleanly to `/far/push`.
pub async fn push_delta(
    home: &Path,
    link: &str,
    epoch: &str,
    since: u64,
    to: u64,
    items: &[Item],
    timeout: Duration,
) -> Option<bool> {
    if !supports_delta(home, link) {
        return None;
    }
    let (_, _, notify) = ack_slot(home, link);
    let frame = DeltaFrame {
        flags: 0,
        since_seq: since,
        to_seq: to,
        epoch: epoch.to_string(),
        items: items.to_vec(),
    };
    let bytes = encode_delta(&frame);
    if bytes.len() > MAX_DELTA_DECODED {
        // Past cap: send gap form (`since = to`, empty items) so receiver streams in pages.
        let gap = encode_delta(&DeltaFrame {
            flags: 0,
            since_seq: to,
            to_seq: to,
            epoch: epoch.to_string(),
            items: vec![],
        });
        if !super::peerws::send_raw(home, link, gap) {
            return None;
        }
    } else if !super::peerws::send_raw(home, link, bytes) {
        return None;
    }
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let (ack_ep, acked, _) = ack_slot(home, link);
        if ack_ep == epoch && acked >= to {
            return Some(true);
        }
        let notified = notify.notified();
        // Re-check after registering the waiter to avoid missed wakeups.
        let (ack_ep2, acked2, _) = ack_slot(home, link);
        if ack_ep2 == epoch && acked2 >= to {
            return Some(true);
        }
        if tokio::time::timeout_at(deadline, notified).await.is_err() {
            return if super::peerws::connected(home, link) {
                Some(false)
            } else {
                None
            };
        }
    }
}

/// Pre-warm the hottest threads for `link` in `FarStore`'s read-through page cache off the async workers,
/// and kick off non-blocking metadata prefetch (`viewer.documents` + root `files.dir`) for the top 4 hot threads
/// so switching to them populates the right pane / rail without waiting on a cold WAN RTT.
pub fn warm_hot(home: &Path, store: &Arc<FarStore>, link: &str) {
    let key = (home.to_path_buf(), link.to_string());
    {
        let mut g = state().lock().unwrap();
        if g.last_warm.get(&key).is_some_and(|t| t.elapsed() < WARM_COOLDOWN) {
            return;
        }
        g.last_warm.insert(key, Instant::now());
    }
    let connected = super::peerws::connected(home, link);
    let s = store.clone();
    let l = link.to_string();
    tokio::task::spawn_blocking(move || {
        let hot = s.hot_threads(&l, HOT_PREFETCH_THREADS);
        for (i, th) in hot.iter().enumerate() {
            let _ = s.prefetch_thread(th);
            if connected && i < 4 {
                let _ = super::farfiles::documents(th);
                let _ = super::farfiles::listing(th, "");
            }
        }
    });
}

/// Immediately re-warm up to `PUSH_REWARM_MAX` recently-mutated remote threads after `FarStore::take`
/// invalidated their stale cache entries, so the next switch hits fresh RAM in < 0.1 ms.
pub fn on_peer_push(store: &Arc<FarStore>, touched: &[String]) {
    if touched.is_empty() {
        return;
    }
    let s = store.clone();
    let hot: Vec<String> = touched.iter().take(PUSH_REWARM_MAX).cloned().collect();
    tokio::task::spawn_blocking(move || {
        for th in hot {
            let _ = s.prefetch_thread(&th);
        }
    });
}

/// Handle an incoming `TAG_FAR_DELTA` frame on `/far/ws` (dispatched from `peerws.rs`).
pub async fn handle_delta_frame(hub: &Arc<Hub>, sync: &Arc<FarSync>, link: &str, frame: DeltaFrame) {
    if !sync.own(link) {
        return;
    }
    let home = hub.cfg.home.clone();

    // 1. Peer acknowledged our outbound delta push.
    if frame.is_ack() {
        let mut g = state().lock().unwrap();
        let entry = g
            .acked
            .entry((home, link.to_string()))
            .or_insert_with(|| (String::new(), 0, Arc::new(Notify::new())));
        if entry.0 != frame.epoch {
            entry.0 = frame.epoch;
            entry.1 = frame.to_seq;
        } else if frame.to_seq > entry.1 {
            entry.1 = frame.to_seq;
        }
        let n = entry.2.clone();
        drop(g);
        n.notify_waiters();
        return;
    }

    // 2. Peer requested incremental `since_seq` delta stream: stream pipelined pages from `Feed`.
    if frame.is_req() {
        let Some(feed) = sync.feed.get() else { return };
        if !feed.ready() {
            return;
        }
        let top = hub.store.len() as u64;
        let own_epoch = feed::epoch(hub);
        let mut cursor = if epoch_changed(&frame.epoch, &own_epoch) {
            0
        } else {
            frame.since_seq
        };
        for page_idx in 0..MAX_STREAM_PAGES {
            let Some((ep, from, head, items, more)) =
                feed.stream_page(hub, top, cursor, &own_epoch, DELTA_BATCH_CHARS).await
            else {
                break;
            };
            let has_more = more && page_idx + 1 < MAX_STREAM_PAGES;
            let flags = if has_more { DELTA_FLAG_MORE } else { 0 };
            let bytes = encode_delta(&DeltaFrame {
                flags,
                since_seq: from,
                to_seq: head,
                epoch: ep,
                items,
            });
            if !super::peerws::send_raw(&home, link, bytes) {
                break;
            }
            if !more {
                break;
            }
            cursor = head;
        }
        return;
    }

    // 3. Incoming delta batch from owner: apply to `FarStore`, invalidate & re-warm hot threads, ACK.
    let cur_epoch = sync.store.epoch(link);
    if epoch_changed(&cur_epoch, &frame.epoch) && frame.since_seq > 0 {
        // Epoch changed mid-stream: ask owner to stream from 0 for the new history.
        let _ = super::peerws::send_raw(&home, link, encode_delta_req(0, ""));
        return;
    }

    let more = frame.has_more();
    let to_seq = frame.to_seq;
    let ep = frame.epoch.clone();
    match sync
        .take_delta(hub, link, &frame.epoch, frame.since_seq, frame.to_seq, frame.items)
        .await
    {
        Ok((true, _)) => {
            // Gap detected: immediately request missing range from our current head (1 RTT).
            let head = sync.store.head(link);
            let cur_ep = sync.store.epoch(link);
            let _ = super::peerws::send_raw(&home, link, encode_delta_req(head, &cur_ep));
        }
        Ok((false, touched)) => {
            for th in &touched {
                super::farblob_cache::invalidate_thread(&home, link, &super::far::local(th));
            }
            on_peer_push(&sync.store, &touched);
            let head = sync.store.head(link);
            let _ = super::peerws::send_raw(&home, link, encode_delta_ack(head.max(to_seq), &ep));
            if !more {
                done_notify(&home, link).notify_waiters();
                warm_hot(&home, &sync.store, link);
            }
        }
        Err(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn delta_frame_roundtrips_raw_compressed_req_and_ack() {
        // Small frame stays uncompressed
        let small = DeltaFrame {
            flags: 0,
            since_seq: 10,
            to_seq: 12,
            epoch: "ep-1".into(),
            items: vec![Item {
                n: 11,
                c: json!({"$":"ThreadRenamed","id":"t1","title":"hi","at":1}),
            }],
        };
        let enc = encode_delta(&small);
        assert_eq!(enc[0], TAG_FAR_DELTA);
        assert_eq!(enc[1] & DELTA_FLAG_DEFLATE, 0, "small frame not compressed");
        assert_eq!(decode_delta(&enc[1..]).unwrap(), small);

        // Large repetitive batch auto-compresses with raw-DEFLATE
        let items: Vec<Item> = (1..=60)
            .map(|n| Item {
                n,
                c: json!({"$":"MessagePosted","thread":"t1","msg":format!("m{n}"),"role":"assistant","text":"repeated engineering log line ".repeat(6),"at":n}),
            })
            .collect();
        let big = DeltaFrame {
            flags: DELTA_FLAG_MORE,
            since_seq: 0,
            to_seq: 60,
            epoch: "sha256=abcdef1234".into(),
            items,
        };
        let enc_big = encode_delta(&big);
        assert_ne!(enc_big[1] & DELTA_FLAG_DEFLATE, 0, "large frame must compress");
        let dec = decode_delta(&enc_big[1..]).unwrap();
        assert_eq!(dec.since_seq, 0);
        assert_eq!(dec.to_seq, 60);
        assert!(dec.has_more());
        assert_eq!(dec.items.len(), 60);

        // Compact REQ and ACK frames
        let req = encode_delta_req(42, "ep-9");
        assert!(req.len() < 40, "req frame is tiny: {} bytes", req.len());
        let dreq = decode_delta(&req[1..]).unwrap();
        assert!(dreq.is_req() && dreq.since_seq == 42 && dreq.epoch == "ep-9" && dreq.items.is_empty());

        let ack = encode_delta_ack(99, "ep-9");
        let dack = decode_delta(&ack[1..]).unwrap();
        assert!(dack.is_ack() && dack.to_seq == 99);
    }

    #[test]
    fn delta_decode_rejects_malformed_and_decompression_bombs() {
        assert!(decode_delta(&[]).is_none());
        assert!(decode_delta(&[0u8; 10]).is_none());

        // Oversized epoch length
        let mut bad_ep = vec![0u8; DELTA_HEADER_LEN];
        bad_ep[17..19].copy_from_slice(&((MAX_EPOCH_LEN + 1) as u16).to_be_bytes());
        assert!(decode_delta(&bad_ep).is_none());

        // Decompression bomb (> 16 MiB of zeroes)
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
        let chunk = vec![b' '; 1 << 20];
        for _ in 0..17 {
            enc.write_all(&chunk).unwrap();
        }
        let bomb_z = enc.finish().unwrap();
        let mut bomb = Vec::with_capacity(DELTA_HEADER_LEN + bomb_z.len());
        bomb.push(DELTA_FLAG_DEFLATE);
        bomb.extend_from_slice(&0u64.to_be_bytes());
        bomb.extend_from_slice(&1u64.to_be_bytes());
        bomb.extend_from_slice(&0u16.to_be_bytes());
        bomb.extend_from_slice(&bomb_z);
        assert!(decode_delta(&bomb).is_none(), "decompression bomb must be rejected");
    }

    /// Real two-hub test over `/far/ws`:
    /// 1. Handshake with `farDelta` triggers automatic 1-RTT binary `TAG_FAR_DELTA` catch-up (no 300s stall).
    /// 2. Hot remote threads are pre-warmed in `FarStore`'s read-through cache (< 1 ms switch, 0 misses).
    /// 3. Live `push_delta` from owner delivers new messages, instantly invalidates only the touched thread,
    ///    and serves the fresh message with zero stale reads.
    /// 4. Backward compatibility: when `farDelta` is absent, `FarSync::pull` falls back cleanly to `/far/log`.
    #[tokio::test(flavor = "multi_thread")]
    async fn two_hub_delta_sync_prefetch_and_push_invalidation_over_far_ws() {
        use crate::api::FarView;
        use crate::net::{
            farstore::FarStore,
            farsync::FarSync,
            feed::Feed,
            peering::tests::{know, link_by_code, node_extra},
            peerws,
            rpc::Router,
        };

        let a = node_extra("farpref-a", false, false, None).await;
        let b = node_extra("farpref-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link = link_by_code(&a, &b).await;

        // Seed 8 threads x 10 messages on Hub A before B connects.
        a.hub
            .commit(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp/p","at":1}))
            .await
            .unwrap();
        let mut seq_at = 2u64;
        for ti in 0..8 {
            let tid = format!("t{ti}");
            a.hub
                .commit(&json!({"$":"ThreadCreated","id":tid,"project":"p1","title":format!("Thread {ti}"),"env":"","branch":"","worktree":"","provider":"claude","model":"","at":seq_at}))
                .await
                .unwrap();
            seq_at += 1;
            for mi in 0..10 {
                a.hub
                    .commit(&json!({"$":"MessagePosted","thread":tid,"msg":format!("m-{ti}-{mi}"),"role":if mi%2==0{"user"}else{"assistant"},"text":format!("hello from {tid} msg {mi}"),"at":seq_at}))
                    .await
                    .unwrap();
                seq_at += 1;
            }
        }

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let feed_a = Feed::new();
        feed_a.start(&a.hub).await;
        let _ = sa.feed.set(feed_a.clone());

        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        b.hub.set_far(sb.store.clone());
        b.hub.set_far_router(Arc::new(Router::with_copy(sb.clone(), false)));

        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url_a = format!("http://127.0.0.1:{}", la.local_addr().unwrap().port());
        let ha = a.hub.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = la.accept().await else { break };
                let h = ha.clone();
                tokio::spawn(async move {
                    let _ = crate::wire::serve(h, s).await;
                });
            }
        });
        let (hb, sb2, l2) = (b.hub.clone(), sb.clone(), link.clone());
        let conn = tokio::spawn(async move {
            let _ = peerws::connect_outbound(hb, sb2, l2, url_a).await;
        });

        // Wait for WS connect + automatic handshake delta catch-up + hot prefetch.
        for _ in 0..150 {
            if sb.store.has(&format!("{link}~t7")) && sb.store.cache_stats().prefetches >= 8 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link));
        assert!(supports_delta(&b.home, &link), "peer advertised farDelta");
        assert!(sb.store.has(&format!("{link}~t0")) && sb.store.has(&format!("{link}~t7")));

        // Remote thread switches hit pre-warmed RAM cache with 0 misses and < 1 ms latency.
        let before_stats = sb.store.cache_stats();
        let t0 = Instant::now();
        for ti in 0..8 {
            let th = format!("{link}~t{ti}");
            let pg = sb.store.page(&th, 0, 32).unwrap();
            assert_eq!(pg.rows.len(), 10);
            assert_eq!(pg.rows[0].text, format!("hello from t{ti} msg 9"));
        }
        let switch_all = t0.elapsed();
        let after_stats = sb.store.cache_stats();
        assert_eq!(after_stats.hits - before_stats.hits, 8, "all 8 hot thread switches hit RAM");
        assert_eq!(after_stats.misses, before_stats.misses, "zero disk misses on warm switch");
        assert!(switch_all < Duration::from_millis(50), "8 warm switches took {switch_all:?}");

        // Live push_delta: commit a new message on Hub A and push over binary TAG_FAR_DELTA.
        let before_head = a.hub.store.len() as u64;
        let new_ev = json!({"$":"MessagePosted","thread":"t0","msg":"m-live-1","role":"assistant","text":"fresh live reply","at":seq_at + 1});
        a.hub.commit(&new_ev).await.unwrap();
        let after_head = a.hub.store.len() as u64;
        let ep = feed::epoch(&a.hub);
        let pushed = push_delta(
            &a.home,
            &link,
            &ep,
            before_head,
            after_head,
            &[Item { n: after_head, c: new_ev }],
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(pushed, Some(true), "binary delta push acked");

        // Verify instant invalidation on t0 and fresh read, while t1 remained cached!
        let stats_post_push = sb.store.cache_stats();
        assert!(stats_post_push.invalidations >= 2, "t0 cache entries invalidated on push");
        let pg0 = sb.store.page(&format!("{link}~t0"), 0, 32).unwrap();
        assert_eq!(pg0.rows[0].text, "fresh live reply");
        let pg1 = sb.store.page(&format!("{link}~t1"), 0, 32).unwrap();
        assert_eq!(pg1.rows[0].text, "hello from t1 msg 9");

        // Backward compatibility: simulate older peer without `farDelta`, verify `/far/log` fallback works.
        crate::net::peerver::record(&b.home, &link, "0.16.0", "old", vec!["peerws".into()]);
        assert!(!supports_delta(&b.home, &link));
        let ev2 = json!({"$":"MessagePosted","thread":"t2","msg":"m-legacy-1","role":"assistant","text":"via legacy /far/log","at":seq_at + 2});
        a.hub.commit(&ev2).await.unwrap();
        assert!(sb.pull(&b.hub, &link).await, "fallback /far/log pull succeeds for older peers");
        let pg2 = sb.store.page(&format!("{link}~t2"), 0, 32).unwrap();
        assert_eq!(pg2.rows[0].text, "via legacy /far/log");

        conn.abort();
        srv.abort();
    }

    /// Real two-hub benchmark over a 120ms simulated WAN RTT TCP proxy:
    /// compares baseline (serial `/far/log` JSON-in-JSON + cold uncached `FarStore::page`)
    /// against v2 (pipelined binary `TAG_FAR_DELTA` + hot-thread read-through cache).
    #[tokio::test(flavor = "multi_thread")]
    async fn two_hub_wan_30ms_before_vs_after_benchmark() {
        use crate::api::FarView;
        use crate::net::{
            farstore::FarStore,
            farsync::FarSync,
            feed::Feed,
            peering::tests::{know, link_by_code, node_extra},
            peerws,
            rpc::Router,
        };
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        async fn pipe_delayed<R, W>(mut reader: R, mut writer: W, d: Duration)
        where
            R: tokio::io::AsyncRead + Unpin + Send + 'static,
            W: tokio::io::AsyncWrite + Unpin + Send + 'static,
        {
            let (tx, mut rx) =
                tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Vec<u8>)>();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                while let Ok(n) = reader.read(&mut buf).await {
                    if n == 0 { break }
                    if tx.send((tokio::time::Instant::now() + d, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            });
            while let Some((deliver_at, chunk)) = rx.recv().await {
                tokio::time::sleep_until(deliver_at).await;
                if writer.write_all(&chunk).await.is_err() { break }
            }
        }

        async fn start_wan_proxy(target_port: u16, one_way_ms: u64) -> (u16, tokio::task::JoinHandle<()>) {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let handle = tokio::spawn(async move {
                loop {
                    let Ok((cli, _)) = listener.accept().await else { break };
                    let Ok(srv) = tokio::net::TcpStream::connect(("127.0.0.1", target_port)).await else { continue };
                    let _ = cli.set_nodelay(true);
                    let _ = srv.set_nodelay(true);
                    let (cr, cw) = cli.into_split();
                    let (sr, sw) = srv.into_split();
                    let d = Duration::from_millis(one_way_ms);
                    tokio::spawn(pipe_delayed(cr, sw, d));
                    tokio::spawn(pipe_delayed(sr, cw, d));
                }
            });
            (port, handle)
        }

        let a = node_extra("wan-bench-a", false, false, None).await;
        let b = node_extra("wan-bench-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link = link_by_code(&a, &b).await;

        // Populate ~1.8 MB of shared history across 12 threads (5 pages of legacy 400KB `/far/log`
        // vs 2 pipelined binary `TAG_FAR_DELTA` frames in 1 RTT).
        a.hub
            .commit(&json!({"$":"ProjectCreated","id":"p1","title":"Bench","root":"/tmp/bench","at":1}))
            .await
            .unwrap();
        let pad = "x".repeat(2400);
        let mut at = 2u64;
        for ti in 0..12 {
            let tid = format!("t{ti}");
            a.hub
                .commit(&json!({"$":"ThreadCreated","id":tid,"project":"p1","title":format!("Bench {ti}"),"env":"","branch":"","worktree":"","provider":"claude","model":"","at":at}))
                .await
                .unwrap();
            at += 1;
            let mut batch = Vec::with_capacity(60);
            for mi in 0..60 {
                batch.push(json!({"$":"MessagePosted","thread":tid,"msg":format!("m-{ti}-{mi}"),"role":if mi%2==0{"user"}else{"assistant"},"text":format!("msg {ti}/{mi} {pad}"),"at":at}));
                at += 1;
            }
            a.hub.commit_many(&batch).await.unwrap();
        }

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let feed_a = Feed::new();
        feed_a.start(&a.hub).await;
        let _ = sa.feed.set(feed_a);

        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        b.hub.set_far(sb.store.clone());
        b.hub.set_far_router(Arc::new(Router::with_copy(sb.clone(), false)));

        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let real_port = la.local_addr().unwrap().port();
        let ha = a.hub.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = la.accept().await else { break };
                let h = ha.clone();
                tokio::spawn(async move {
                    let _ = crate::wire::serve(h, s).await;
                });
            }
        });
        // 120ms WAN RTT (60ms one-way) gives 5 serial legacy `/far/log` RTTs (~600ms network) vs 1 pipelined
        // v2 `TAG_FAR_DELTA` RTT (~120ms network), cleanly separating protocol cost from debug-build CPU/disk noise on CI VMs.
        let (proxy_port, proxy) = start_wan_proxy(real_port, 60).await;
        let url_proxy = format!("http://127.0.0.1:{proxy_port}");
        let (hb, sb2, l2) = (b.hub.clone(), sb.clone(), link.clone());
        let conn = tokio::spawn(async move {
            let _ = peerws::connect_outbound(hb, sb2, l2, url_proxy).await;
        });

        // Wait for WS + binary TAG_FAR_DELTA auto-catchup over 120ms WAN RTT
        let t_sync_start = Instant::now();
        for _ in 0..300 {
            if sb.store.has(&format!("{link}~t11")) && sb.store.cache_stats().prefetches >= 12 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let after_sync_ms = t_sync_start.elapsed().as_secs_f64() * 1000.0;
        assert!(sb.store.has(&format!("{link}~t11")));

        // Measure AFTER: warm remote thread switch latencies (24 switches across 12 threads)
        let mut warm_ms = Vec::with_capacity(24);
        for round in 0..2 {
            for ti in 0..12 {
                let th = format!("{link}~t{ti}");
                let t0 = Instant::now();
                let pg = sb.store.page(&th, 0, 32).unwrap();
                warm_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                assert_eq!(pg.ids.len(), 32, "round {round} t{ti}");
                assert_eq!(pg.rows.len(), 49, "32 + 17 lookahead rows");
            }
        }
        warm_ms.sort_by(|x, y| x.partial_cmp(y).unwrap());
        let warm_p50 = warm_ms[warm_ms.len() / 2];
        let warm_p95 = warm_ms[(warm_ms.len() * 95) / 100];

        // Measure sidebar preview hydration (12 remote threads, cap=8) while still pre-warmed (0 misses)
        let t_side_warm = Instant::now();
        for ti in 0..12 {
            let _ = sb.store.page(&format!("{link}~t{ti}"), 0, 8).unwrap();
        }
        let side_warm_ms = t_side_warm.elapsed().as_secs_f64() * 1000.0;

        // Measure COLD uncached switch latencies (invalidate before each read)
        let mut cold_ms = Vec::with_capacity(12);
        for ti in 0..12 {
            let th = format!("{link}~t{ti}");
            sb.store.invalidate_thread(&th);
            let t0 = Instant::now();
            let pg = sb.store.page(&th, 0, 32).unwrap();
            cold_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(pg.ids.len(), 32);
        }
        cold_ms.sort_by(|x, y| x.partial_cmp(y).unwrap());
        let cold_p50 = cold_ms[cold_ms.len() / 2];
        let cold_p95 = cold_ms[(cold_ms.len() * 95) / 100];

        // Measure COLD sidebar preview hydration (after invalidation)
        sb.store.invalidate_link(&link);
        let t_side_cold = Instant::now();
        for ti in 0..12 {
            let _ = sb.store.page(&format!("{link}~t{ti}"), 0, 8).unwrap();
        }
        let side_cold_ms = t_side_cold.elapsed().as_secs_f64() * 1000.0;

        // Compare medians so a single scheduling or disk stall on a shared runner cannot
        // decide the result. Alternate which protocol runs first on the same WAN link.
        let expected_head = a.hub.store.len() as u64;
        let mut legacy = [Duration::ZERO; 3];
        let mut delta = [Duration::ZERO; 3];
        for round in 0..legacy.len() {
            for binary in [round % 2 == 1, round % 2 == 0] {
                // Let the preceding pull's background prefetch finish before clearing the mirror.
                tokio::time::sleep(Duration::from_millis(150)).await;
                assert!(sb.store.drop_link(&link));
                assert_eq!(sb.store.head(&link), 0);
                let (version, name, features) = if binary {
                    ("0.16.4", "v2", crate::net::peerver::PEER_FEATURES.iter().map(|s| (*s).to_string()).collect())
                } else {
                    ("0.16.0", "legacy", vec!["peerws".into()])
                };
                crate::net::peerver::record(&b.home, &link, version, name, features);
                assert_eq!(supports_delta(&b.home, &link), binary);
                let start = Instant::now();
                assert!(sb.pull(&b.hub, &link).await, "{name} pull completes in round {round}");
                let elapsed = start.elapsed();
                assert_eq!(sb.store.head(&link), expected_head, "{name} must catch up fully");
                assert!(sb.store.has(&format!("{link}~t11")));
                if binary { delta[round] = elapsed; } else { legacy[round] = elapsed; }
            }
        }
        legacy.sort_unstable();
        delta.sort_unstable();
        let before_sync_ms = legacy[1].as_secs_f64() * 1000.0;
        let v2_sync_ms = delta[1].as_secs_f64() * 1000.0;

        eprintln!(
            "BENCH farprefetch (120ms WAN RTT, ~1.8MB / 12 threads):\n  sync catchup p50 (3 pulls): legacy /far/log={before_sync_ms:.2}ms vs v2 TAG_FAR_DELTA={v2_sync_ms:.2}ms ({:.1}x faster) [auto_connect={after_sync_ms:.2}ms]\n  thread switch: cold_disk p50={cold_p50:.3}ms p95={cold_p95:.3}ms vs warm_cache p50={warm_p50:.3}ms p95={warm_p95:.3}ms ({:.1}x faster)\n  12-thread sidebar hydrate: cold={side_cold_ms:.3}ms vs warm={side_warm_ms:.3}ms ({:.1}x faster)\n  stats={:?}",
            before_sync_ms / v2_sync_ms.max(0.001),
            cold_p50 / warm_p50.max(0.001),
            side_cold_ms / side_warm_ms.max(0.001),
            sb.store.cache_stats()
        );
        assert!(warm_p95 < 5.0, "warm remote thread switch p95 must be under 5ms (got {warm_p95:.3}ms)");
        assert!(cold_p50 > warm_p50, "warm cache must beat cold disk read");
        assert!(v2_sync_ms < before_sync_ms, "pipelined binary TAG_FAR_DELTA must beat legacy /far/log (v2={v2_sync_ms:.1}ms vs legacy={before_sync_ms:.1}ms)");

        conn.abort();
        proxy.abort();
        srv.abort();
    }
}
