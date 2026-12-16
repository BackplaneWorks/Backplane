//! Phase 2a/2b: persistent hub-to-hub binary WebSocket (`/far/ws`, docs/remote-architecture.md §5.2, §9.8).
//!
//! Replaces per-call `curl` + `0600` temp file + `fsync` in `net/botnet.rs` and eliminates `viewer.pull`
//! base64 long-polling when a persistent socket is connected between two of the owner's machines (both
//! `http://` LAN/Tailscale and `https://` Tailscale Serve / Cloud Hubs via `rustls` WSS), while falling
//! back transparently to HTTP `/far/*` for older hubs without `/far/ws`.
//!
//! Wire framing (WebSocket Binary messages, 1-byte tag):
//! - `0x00` + UTF-8 JSON control/RPC message (uncompressed, <= 256 B)
//! - `0x01` + raw-DEFLATE(UTF-8 JSON) control/RPC message (compressed, > 256 B)
//! - `0x02` + `sub: u64 (BE)` + raw binary bytes (viewer CBOR plot frame — zero base64!)
//! - `0x03` + `sub: u64 (BE)` + UTF-8 JSON bytes (viewer JSON frame)
//! - `0x04` + `req_id: u64 (BE)` + `sha256: [u8; 32]` + `offset: u64 (BE)` + `total: u64 (BE)` + raw blob bytes (v2, zero base64, no 256 KiB cap)
//! - `0x05` + `stream_id: u64 (BE)` + `flags: u8` + raw/DEFLATE op-sync batch bytes (v2)
//! - `0x06` + `exec_id: u64 (BE)` + `channel: u8` + `seq: u64 (BE)` + raw exec stream bytes (v2)
//!
//! - `0x08` binary blob RPC
//! - `0x09` negotiated pack1 (net/peerpack.rs)
//!
//! Control JSON messages:
//! - `{"k":"req","id":u64,"path":"/far/rpc"|"/far/push"|"/far/log","body":"..."}`
//! - `{"k":"rep","id":u64,"code":u16,"body":"..."}`
//! - `{"k":"live","thread":"<local_id>","text":"..."}` (0-RTT live streamed Bub / agent text)
//! - `{"k":"live_end","thread":"<local_id>"}`
//! - `{"k":"design","project":"<local_id>","kind":"kicad"|"solidcraft","sig":"..."}` (its design files changed: net/farwatch.rs)
//! - `{"k":"models","models":"..."}` (peer's updated `models` capability JSON after CLI detection or gateway change)
//! - `{"k":"peer_draining","reason":"build"|"restart"|"stop","build":"...","at":u64,"deadline_ms":u64}` (planned restart notice from restarting.rs)
use super::{botnet, far, farsync::FarSync, peerpack, sign};
use crate::{auth::Req, hub::Hub};

#[path = "opsync.rs"]
pub mod opsync;
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::TcpStream,
    sync::{mpsc, oneshot, watch, Semaphore},
};
use tokio_tungstenite::{
    tungstenite::{client::IntoClientRequest, http::HeaderValue, Message},
    Connector, WebSocketStream,
};

pub const TAG_JSON: u8 = 0x00;
pub const TAG_JSON_Z: u8 = 0x01;
pub const TAG_VRAW: u8 = 0x02;
pub const TAG_VJSON: u8 = 0x03;
pub const TAG_BLOB: u8 = 0x04;
pub const TAG_OPS: u8 = 0x05;
pub const TAG_EXEC_STREAM: u8 = 0x06;
pub const TAG_FAR_DELTA: u8 = super::farprefetch::TAG_FAR_DELTA;
pub const TAG_BLOB_RPC: u8 = 0x08;

pub const BLOB_RPC_REQ: u8 = 0x01;
pub const BLOB_RPC_REP: u8 = 0x02;
pub const BLOB_RPC_FLAG_DEFLATE: u8 = 0x01;

pub const OPS_FLAG_RAW: u8 = 0x00;
pub const OPS_FLAG_DEFLATE: u8 = 0x01;

pub const EXEC_STDOUT: u8 = 0;
pub const EXEC_STDERR: u8 = 1;
pub const EXEC_EXIT: u8 = 2;
pub const EXEC_STDIN: u8 = 3;

const BLOB_HEADER_LEN: usize = 8 + 32 + 8 + 8; // req_id + sha256 + offset + total
const BLOB_RPC_HEADER_LEN: usize = 1 + 1 + 8 + 4; // kind + flags + req_id + meta_len
const BLOB_COMPRESS_MIN: usize = 512;
const MAX_BLOB_META: usize = 64 << 10;
const OPS_HEADER_LEN: usize = 8 + 1; // stream_id + flags
const EXEC_HEADER_LEN: usize = 8 + 1 + 8; // exec_id + channel + seq

const MIN_DRAIN_MS: u64 = 1_000;
const MAX_DRAIN_MS: u64 = 120_000;
const DEFAULT_DRAIN_MS: u64 = 30_000;
const COMPRESS_MIN: usize = 256;
const MAX_DECODED: usize = 16 << 20; // 16 MiB cap against decompression bombs
const MAX_RPC_BODY: usize = 256 << 10;
const MAX_INFLIGHT_REQ: usize = 32;
const REQ_TIMEOUT: Duration = Duration::from_secs(20);
const IDLE_TIMEOUT: Duration = Duration::from_secs(75);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const RECONNECT_MIN: Duration = Duration::from_secs(2);
const RECONNECT_MAX: Duration = Duration::from_secs(30);
/// The dial loop's round: `DIAL_EVERY` plus up to `DIAL_JITTER_MS` chosen anew each round.
const DIAL_EVERY: Duration = Duration::from_secs(3);
const DIAL_JITTER_MS: u64 = 2000;

/// How long the dial loop waits before its next round, from two random bytes.
/// Two linked `http://` hubs each dial the other. A new session replaces the one a hub already holds for that link, so when
/// both dial inside the same few milliseconds each end shuts down the socket the other end kept and both die at once. On a
/// fixed round the two then dial together again, every round, for good (seen through a relay bridge: a socket every 3 s, each
/// closed within 40 ms, and everything on the slow HTTP fallback). A round of a different length each time, on each hub,
/// takes the two out of step, so a collision is not repeated.
fn dial_pause(r: [u8; 2]) -> Duration {
    DIAL_EVERY + Duration::from_millis(u64::from(u16::from_le_bytes(r)) % (DIAL_JITTER_MS + 1))
}

static NEXT_REQ_ID: AtomicU64 = AtomicU64::new(1);

/// Encode a JSON control frame (`0x00` raw, or `0x01` raw-DEFLATE when > 256 B).
pub fn encode_json(v: &Value) -> Vec<u8> {
    let raw = v.to_string();
    let bytes = raw.as_bytes();
    if bytes.len() > COMPRESS_MIN {
        let mut enc = DeflateEncoder::new(Vec::with_capacity(bytes.len() / 2 + 16), Compression::fast());
        if enc.write_all(bytes).is_ok() {
            if let Ok(z) = enc.finish() {
                if z.len() < bytes.len() {
                    let mut out = Vec::with_capacity(1 + z.len());
                    out.push(TAG_JSON_Z);
                    out.extend_from_slice(&z);
                    return out;
                }
            }
        }
    }
    let mut out = Vec::with_capacity(1 + bytes.len());
    out.push(TAG_JSON);
    out.extend_from_slice(bytes);
    out
}

/// Encode a raw binary viewer frame (`0x02` + sub BE + payload, zero base64).
pub fn encode_vraw(sub: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(9 + payload.len());
    out.push(TAG_VRAW);
    out.extend_from_slice(&sub.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// Encode a JSON viewer frame (`0x03` + sub BE + UTF-8 JSON).
pub fn encode_vjson(sub: u64, v: &Value) -> Vec<u8> {
    let raw = v.to_string();
    let mut out = Vec::with_capacity(9 + raw.len());
    out.push(TAG_VJSON);
    out.extend_from_slice(&sub.to_be_bytes());
    out.extend_from_slice(raw.as_bytes());
    out
}

/// Encode a raw binary blob chunk (`0x04` + req_id BE + sha256[32] + offset BE + total BE + data).
pub fn encode_blob(req_id: u64, sha256: [u8; 32], offset: u64, total: u64, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + BLOB_HEADER_LEN + data.len());
    out.push(TAG_BLOB);
    out.extend_from_slice(&req_id.to_be_bytes());
    out.extend_from_slice(&sha256);
    out.extend_from_slice(&offset.to_be_bytes());
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// Encode an op-sync batch frame (`0x05` + stream_id BE + flags + raw/DEFLATE payload).
pub fn encode_ops(stream_id: u64, payload: &[u8]) -> Vec<u8> {
    if payload.len() > COMPRESS_MIN {
        let mut enc = DeflateEncoder::new(Vec::with_capacity(payload.len() / 2 + 16), Compression::fast());
        if enc.write_all(payload).is_ok() {
            if let Ok(z) = enc.finish() {
                if z.len() < payload.len() {
                    let mut out = Vec::with_capacity(1 + OPS_HEADER_LEN + z.len());
                    out.push(TAG_OPS);
                    out.extend_from_slice(&stream_id.to_be_bytes());
                    out.push(OPS_FLAG_DEFLATE);
                    out.extend_from_slice(&z);
                    return out;
                }
            }
        }
    }
    let mut out = Vec::with_capacity(1 + OPS_HEADER_LEN + payload.len());
    out.push(TAG_OPS);
    out.extend_from_slice(&stream_id.to_be_bytes());
    out.push(OPS_FLAG_RAW);
    out.extend_from_slice(payload);
    out
}

/// Encode a raw binary exec stream frame (`0x06` + exec_id BE + channel + seq BE + payload).
pub fn encode_exec_stream(exec_id: u64, channel: u8, seq: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + EXEC_HEADER_LEN + payload.len());
    out.push(TAG_EXEC_STREAM);
    out.extend_from_slice(&exec_id.to_be_bytes());
    out.push(channel);
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// Heuristic check for already-compressed formats so we don't burn CPU deflating PNG/JPEG/PDF/ZIP/ZSTD.
pub fn looks_incompressible(b: &[u8]) -> bool {
    if b.len() < 4 {
        return true;
    }
    b.starts_with(b"\x89PNG")
        || b.starts_with(&[0xFF, 0xD8, 0xFF])
        || b.starts_with(b"%PDF")
        || b.starts_with(b"PK\x03\x04")
        || b.starts_with(&[0x1F, 0x8B])
        || b.starts_with(&[0x28, 0xB5, 0x2F, 0xFD])
        || b.starts_with(b"GIF8")
        || b.starts_with(b"wOF2")
        || b.starts_with(b"\xFD7zXZ")
        || b.starts_with(b"BZh")
        || (b.len() >= 12 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP")
        || (b.len() >= 8 && &b[4..8] == b"ftyp")
}

/// Encode a binary blob RPC request or reply frame (`TAG_BLOB_RPC = 0x08`, zero base64, adaptive raw-DEFLATE).
pub fn encode_blob_rpc(kind: u8, req_id: u64, meta: &Value, payload: &[u8]) -> Vec<u8> {
 encode_blob_rpc_with(kind,req_id,meta,payload,false)
}
pub(super) fn encode_blob_rpc_with(kind: u8, req_id: u64, meta: &Value, payload: &[u8],pack:bool) -> Vec<u8> {
    let meta_str = meta.to_string();
    let meta_bytes = meta_str.as_bytes();
    let mut flags: u8 = 0;
    let compressed: Option<Vec<u8>> = if payload.len() > BLOB_COMPRESS_MIN && !looks_incompressible(payload) {
        let mut enc = DeflateEncoder::new(Vec::with_capacity(payload.len() / 2 + 16), if pack && payload.len()>=4096 {Compression::best()}else{Compression::fast()});
        if enc.write_all(payload).is_ok() {
            enc.finish().ok().filter(|z| z.len() < payload.len() * 9 / 10)
        } else {
            None
        }
    } else {
        None
    };
    let body: &[u8] = match compressed.as_deref() {
        Some(z) => {
            flags |= BLOB_RPC_FLAG_DEFLATE;
            z
        }
        None => payload,
    };
    let mut out = Vec::with_capacity(1 + BLOB_RPC_HEADER_LEN + meta_bytes.len() + body.len());
    out.push(TAG_BLOB_RPC);
    out.push(kind);
    out.push(flags);
    out.extend_from_slice(&req_id.to_be_bytes());
    out.extend_from_slice(&(meta_bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(meta_bytes);
    out.extend_from_slice(body);
    out
}

#[derive(Debug, PartialEq)]
pub enum Frame {
    Json(Value),
    VRaw(u64, Vec<u8>),
    VJson(u64, Value),
    Blob {
        req_id: u64,
        sha256: [u8; 32],
        offset: u64,
        total: u64,
        data: Vec<u8>,
    },
    BlobRpc {
        kind: u8,
        req_id: u64,
        meta: Value,
        payload: Vec<u8>,
    },
    Ops {
        stream_id: u64,
        payload: Vec<u8>,
    },
    ExecStream {
        exec_id: u64,
        channel: u8,
        seq: u64,
        payload: Vec<u8>,
    },
    FarDelta(super::farprefetch::DeltaFrame),
}

/// Decode one binary frame from `/far/ws`.
pub fn decode_frame(data: &[u8]) -> Option<Frame> {
    let (&tag, rest) = data.split_first()?;
    match tag {
        TAG_JSON => serde_json::from_slice(rest).ok().map(Frame::Json),
        TAG_JSON_Z => {
            let mut dec = DeflateDecoder::new(rest);
            let mut out = Vec::new();
            let mut limited = (&mut dec).take((MAX_DECODED + 1) as u64);
            limited.read_to_end(&mut out).ok()?;
            if out.len() > MAX_DECODED {
                return None;
            }
            serde_json::from_slice(&out).ok().map(Frame::Json)
        }
        TAG_VRAW => {
            if rest.len() < 8 {
                return None;
            }
            let sub = u64::from_be_bytes(rest[..8].try_into().ok()?);
            Some(Frame::VRaw(sub, rest[8..].to_vec()))
        }
        TAG_VJSON => {
            if rest.len() < 8 {
                return None;
            }
            let sub = u64::from_be_bytes(rest[..8].try_into().ok()?);
            let v = serde_json::from_slice(&rest[8..]).ok()?;
            Some(Frame::VJson(sub, v))
        }
        TAG_BLOB => {
            if rest.len() < BLOB_HEADER_LEN || rest.len() - BLOB_HEADER_LEN > MAX_DECODED {
                return None;
            }
            let req_id = u64::from_be_bytes(rest[0..8].try_into().ok()?);
            let sha256: [u8; 32] = rest[8..40].try_into().ok()?;
            let offset = u64::from_be_bytes(rest[40..48].try_into().ok()?);
            let total = u64::from_be_bytes(rest[48..56].try_into().ok()?);
            Some(Frame::Blob {
                req_id,
                sha256,
                offset,
                total,
                data: rest[56..].to_vec(),
            })
        }
        TAG_OPS => {
            if rest.len() < OPS_HEADER_LEN {
                return None;
            }
            let stream_id = u64::from_be_bytes(rest[0..8].try_into().ok()?);
            let flags = rest[8];
            let body = &rest[9..];
            let payload = match flags {
                OPS_FLAG_RAW => {
                    if body.len() > MAX_DECODED {
                        return None;
                    }
                    body.to_vec()
                }
                OPS_FLAG_DEFLATE => {
                    let mut dec = DeflateDecoder::new(body);
                    let mut out = Vec::new();
                    let mut limited = (&mut dec).take((MAX_DECODED + 1) as u64);
                    limited.read_to_end(&mut out).ok()?;
                    if out.len() > MAX_DECODED {
                        return None;
                    }
                    out
                }
                _ => return None,
            };
            Some(Frame::Ops { stream_id, payload })
        }
        TAG_EXEC_STREAM => {
            if rest.len() < EXEC_HEADER_LEN || rest.len() - EXEC_HEADER_LEN > MAX_DECODED {
                return None;
            }
            let exec_id = u64::from_be_bytes(rest[0..8].try_into().ok()?);
            let channel = rest[8];
            let seq = u64::from_be_bytes(rest[9..17].try_into().ok()?);
            Some(Frame::ExecStream {
                exec_id,
                channel,
                seq,
                payload: rest[17..].to_vec(),
            })
        }
        TAG_BLOB_RPC => {
            if rest.len() < BLOB_RPC_HEADER_LEN {
                return None;
            }
            let kind = rest[0];
            let flags = rest[1];
            let req_id = u64::from_be_bytes(rest[2..10].try_into().ok()?);
            let meta_len = u32::from_be_bytes(rest[10..14].try_into().ok()?) as usize;
            if meta_len > MAX_BLOB_META || BLOB_RPC_HEADER_LEN.checked_add(meta_len).is_none_or(|end| end > rest.len()) {
                return None;
            }
            let meta: Value = serde_json::from_slice(&rest[14..14 + meta_len]).ok()?;
            let raw_body = &rest[14 + meta_len..];
            let payload = if (flags & BLOB_RPC_FLAG_DEFLATE) != 0 {
                let mut dec = DeflateDecoder::new(raw_body);
                let mut out = Vec::new();
                let mut limited = (&mut dec).take((MAX_DECODED + 1) as u64);
                limited.read_to_end(&mut out).ok()?;
                if out.len() > MAX_DECODED {
                    return None;
                }
                out
            } else {
                if raw_body.len() > MAX_DECODED {
                    return None;
                }
                raw_body.to_vec()
            };
            Some(Frame::BlobRpc {
                kind,
                req_id,
                meta,
                payload,
            })
        }
        TAG_FAR_DELTA => super::farprefetch::decode_delta(rest).map(Frame::FarDelta),
        _ => None,
    }
}

type OpsHandler = Arc<dyn Fn(&str, u64, Vec<u8>) + Send + Sync>;
type ExecHandler = Arc<dyn Fn(&str, u64, u8, u64, Vec<u8>) + Send + Sync>;

#[derive(Clone, Debug)]
struct DrainState {
    reason: String,
    build: String,
    until: std::time::Instant,
}

struct PeerHandle {
    memo: Arc<super::quiet::Memo>,
    pack: Arc<std::sync::atomic::AtomicBool>,
    uploads: Mutex<peerpack::Uploads>,
    tx: mpsc::Sender<Vec<u8>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<(u16, String)>>>>,
    pending_blob: Arc<Mutex<HashMap<u64, oneshot::Sender<(Value, Vec<u8>)>>>>,
    shutdown_tx: watch::Sender<bool>,
}

#[derive(Default)]
struct Registry {
    syncs: HashMap<PathBuf, Arc<FarSync>>,
    peers: HashMap<(PathBuf, String), Arc<PeerHandle>>,
    draining: HashMap<(PathBuf, String), DrainState>,
    last_ws_ts: HashMap<(PathBuf, String), u64>,
    ops_handlers: HashMap<PathBuf, OpsHandler>,
    exec_handlers: HashMap<PathBuf, ExecHandler>,
}

/// Monotonic Unix-second timestamp for outbound `/far/ws` upgrade signatures per `(home, link)`.
/// `/far/ws` signs an empty body, so reconnecting within the same wall-clock second would otherwise
/// reuse the exact `(ts, sig)` pair and be rejected by the peer's `Seen` replay cache (`401 already seen`).
/// Bumping by 1 second stays well inside `sign::WINDOW` (300 s) and remains wire-compatible with older hubs.
fn next_ws_ts(home: &Path, link: &str, now: u64) -> u64 {
    let mut r = reg().lock().unwrap();
    let entry = r.last_ws_ts.entry((home.to_path_buf(), link.to_string())).or_insert(0);
    let next = now.max(entry.saturating_add(1));
    *entry = next;
    next
}

fn reg() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Register a hub's `FarSync` and start background outbound `/far/ws` maintenance + live-delta streaming.
pub fn start(hub: &Arc<Hub>, sync: Arc<FarSync>) {
    reg().lock().unwrap().syncs.insert(hub.cfg.home.clone(), sync.clone());
    if crate::copy::on() {
        return;
    }
    // 1. Live streamed text forwarder: broadcasts local `delta` / `delta_end` frames to all connected owner peers in 0 RTT.
    {
        let hub_w = Arc::downgrade(hub);
        let home = hub.cfg.home.clone();
        let mut rx = hub.frames.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(v) => {
                        let t = v["t"].as_str().unwrap_or("");
                        if t != "delta" && t != "delta_end" {
                            continue;
                        }
                        let thread = v["thread"].as_str().unwrap_or("");
                        // Never re-broadcast mirrored far threads (prevents loops) or empty thread ids.
                        if thread.is_empty() || far::is(thread) {
                            continue;
                        }
                        if hub_w.upgrade().is_none() {
                            return;
                        }
                        let msg = if t == "delta" {
                            json!({"k":"live","thread":thread,"text":v["text"].as_str().unwrap_or("")})
                        } else {
                            json!({"k":"live_end","thread":thread})
                        };
                        let bytes = encode_json(&msg);
                        let handles: Vec<Arc<PeerHandle>> = reg()
                            .lock()
                            .unwrap()
                            .peers
                            .iter()
                            .filter(|((h, _), _)| h == &home)
                            .map(|(_, p)| p.clone())
                            .collect();
                        for p in handles {
                            let _ = p.tx.try_send(bytes.clone());
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        });
    }

    // 2. Outbound `/far/ws` connector for both `http://` (LAN/Tailscale) and `https://` (Tailscale Serve / Cloud Hubs via rustls WSS).
    {
        let hub_w = Arc::downgrade(hub);
        tokio::spawn(async move {
            let mut dialing: HashMap<String, std::time::Instant> = HashMap::new();
            loop {
                let r = super::pairing::urandom(2);
                tokio::time::sleep(dial_pause([r[0], r[1]])).await;
                let Some(hub) = hub_w.upgrade() else { return };
                let links = super::rpc::machines_of(&sync);
                for (link, _, url) in links {
                    if !is_dialable_url(&url) {
                        continue;
                    }
                    if connected(&hub.cfg.home, &link) {
                        dialing.remove(&link);
                        continue;
                    }
                    if dialing.get(&link).is_some_and(|t| t.elapsed() < RECONNECT_MIN) {
                        continue;
                    }
                    dialing.insert(link.clone(), std::time::Instant::now());
                    let (h2, s2, l2, u2) = (hub.clone(), sync.clone(), link.clone(), url.clone());
                    tokio::spawn(async move {
                        let _ = connect_outbound(h2, s2, l2, u2).await;
                    });
                }
            }
        });
    }
}

/// Whether a peer URL can be dialed outbound over `/far/ws` (`http://` -> `ws://`, `https://` -> `wss://`).
pub fn is_dialable_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// Convert a peer base URL into `(ws_url, is_tls)`.
pub fn ws_url_for(url: &str) -> Option<(String, bool)> {
    let base = botnet::url_base(url);
    if let Some(rest) = base.strip_prefix("https://") {
        Some((format!("wss://{rest}/far/ws"), true))
    } else if let Some(rest) = base.strip_prefix("http://") {
        Some((format!("ws://{rest}/far/ws"), false))
    } else {
        None
    }
}

fn default_tls_config() -> Arc<rustls::ClientConfig> {
    static CFG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CFG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let native = rustls_native_certs::load_native_certs();
        for cert in native.certs {
            let _ = roots.add(cert);
        }
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("rustls default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Arc::new(cfg)
    })
    .clone()
}

pub(crate) fn memo(home: &Path, link: &str) -> Option<Arc<super::quiet::Memo>> {
    let r = reg().lock().unwrap();
    let h = r.peers.get(&(home.to_path_buf(), link.to_owned()))?;
    h.pack.load(Ordering::Acquire).then(|| h.memo.clone())
}

/// Whether a live `/far/ws` socket is currently open for `(home, link)`.
pub fn connected(home: &Path, link: &str) -> bool {
    reg()
        .lock()
        .unwrap()
        .peers
        .contains_key(&(home.to_path_buf(), link.to_string()))
}

/// Test-only: gracefully close an active `/far/ws` session via `shutdown_tx` so `run_session` runs its real disconnect cleanup.
#[cfg(test)]
pub fn disconnect(home: &Path, link: &str) {
    if let Some(h) = reg()
        .lock()
        .unwrap()
        .peers
        .get(&(home.to_path_buf(), link.to_string()))
        .cloned()
    {
        let _ = h.shutdown_tx.send(true);
    }
}

/// Test-only: remove a peer's WS handle immediately after aborting its task so callers observe disconnect without waiting REQ_TIMEOUT.
#[cfg(test)]
pub fn disconnect_for_test(home: &Path, link: &str) {
    reg()
        .lock()
        .unwrap()
        .peers
        .remove(&(home.to_path_buf(), link.to_string()));
}

/// Send a signed-authenticated RPC (`/far/rpc`, `/far/push`, `/far/log`) over the persistent `/far/ws` socket if open.
/// Returns `None` when no socket is open so the caller falls back cleanly to HTTP `botnet::signed`.
pub async fn call(home: &Path, link: &str, path: &str, body: &str) -> Option<(u16, String)> {
    let handle = reg()
        .lock()
        .unwrap()
        .peers
        .get(&(home.to_path_buf(), link.to_string()))
        .cloned()?;
    let id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    handle.pending.lock().unwrap().insert(id, tx);
    let frame = encode_json(&json!({"k":"req","id":id,"path":path,"body":body}));
    if handle.tx.send(frame).await.is_err() {
        handle.pending.lock().unwrap().remove(&id);
        return None;
    }
    match tokio::time::timeout(REQ_TIMEOUT, rx).await {
        Ok(Ok(resp)) => Some(resp),
        _ => {
            handle.pending.lock().unwrap().remove(&id);
            None
        }
    }
}

/// Push a viewer frame directly to a connected peer over `/far/ws` (zero base64, zero long-poll).
pub fn push_viewer_raw(home: &Path, link: &str, sub: u64, payload: &[u8]) -> bool {
    let handle = reg()
        .lock()
        .unwrap()
        .peers
        .get(&(home.to_path_buf(), link.to_string()))
        .cloned();
    match handle {
        Some(h) => h.tx.try_send(encode_vraw(sub, payload)).is_ok(),
        None => false,
    }
}

pub fn push_viewer_json(home: &Path, link: &str, sub: u64, v: &Value) -> bool {
    let handle = reg()
        .lock()
        .unwrap()
        .peers
        .get(&(home.to_path_buf(), link.to_string()))
        .cloned();
    match handle {
        Some(h) => h.tx.try_send(encode_vjson(sub, v)).is_ok(),
        None => false,
    }
}

/// Send one small control message (`{"k":...}`) to a connected peer; false when no socket is open or its queue is full.
pub fn send_json(home: &Path, link: &str, v: &Value) -> bool {
    let handle = reg().lock().unwrap().peers.get(&(home.to_path_buf(), link.to_string())).cloned();
    handle.is_some_and(|h| h.tx.try_send(encode_json(v)).is_ok())
}

/// Send one pre-encoded raw binary frame (e.g. `TAG_FAR_DELTA`) to a connected peer; false when no socket is open or its queue is full.
pub fn send_raw(home: &Path, link: &str, bytes: Vec<u8>) -> bool {
    let handle = reg().lock().unwrap().peers.get(&(home.to_path_buf(), link.to_string())).cloned();
    handle.is_some_and(|h| h.tx.try_send(bytes).is_ok())
}

/// Pin the staged bases we can still read on this connection.
pub(super) fn uploads(home:&Path,link:&str)->peerpack::Held{
    let r=reg().lock().unwrap();
    let Some(h)=r.peers.get(&(home.to_path_buf(),link.to_owned())) else{return vec![]};
    if !h.pack.load(Ordering::Acquire){return vec![]}
    let bases=h.uploads.lock().unwrap().bases();
    bases
}
pub(super) fn completed(home:&Path,link:&str,sha:&str){
    let Some(bytes)=super::farblob_cache::get_mem(home,sha) else{return};
    if !(512..=4<<20).contains(&bytes.len()){return}
    if let Some(h)=reg().lock().unwrap().peers.get(&(home.to_path_buf(),link.to_owned())){
        if h.pack.load(Ordering::Acquire){h.uploads.lock().unwrap().completed(sha.into(),&bytes)}
    }
}
/// Whether `(home, link)` has an open `/far/ws` socket and the peer advertised v2 binary frames (`peerwsV2`).
pub fn supports_v2(home: &Path, link: &str) -> bool {
    connected(home, link) && super::peerver::has_feature(home, link, "peerwsV2")
}

/// Whether `(home, link)` has an open `/far/ws` socket and the peer advertised `TAG_BLOB_RPC` (`binBlob`).
pub fn supports_blob_rpc(home: &Path, link: &str) -> bool {
    connected(home, link) && super::peerver::has_feature(home, link, "binBlob")
}

/// Send a binary blob RPC over `/far/ws` (`TAG_BLOB_RPC = 0x08`, zero base64, adaptive raw-DEFLATE).
/// Returns `None` when no socket is open or the peer does not advertise `"binBlob"` (transparent fallback).
pub async fn call_blob_rpc(
    home: &Path,
    link: &str,
    method: &str,
    params: &Value,
    payload: &[u8],
) -> Option<Result<(Value, Vec<u8>), String>> {
    if !super::peerver::has_feature(home, link, "binBlob") {
        return None;
    }
    let handle = reg()
        .lock()
        .unwrap()
        .peers
        .get(&(home.to_path_buf(), link.to_string()))
        .cloned()?;
    let id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    if method=="stage.delta" && !handle.pack.load(Ordering::Acquire){return None}
    handle.pending_blob.lock().unwrap().insert(id, tx);
    let mut meta = json!({"m": method, "p": params});
    let held = handle.uploads.lock().unwrap().offer(&mut meta);
    let frame = encode_blob_rpc(BLOB_RPC_REQ, id, &meta, payload);
    if handle.tx.send(frame).await.is_err() {
        handle.pending_blob.lock().unwrap().remove(&id);
        return None;
    }
    match tokio::time::timeout(REQ_TIMEOUT, rx).await {
        Ok(Ok((mut rep_meta, rep_payload))) => {
            if rep_meta["ok"] == true {
                #[cfg(test)]
                if rep_meta.get("reuseSha").is_some(){handle.memo.reused.fetch_add(1,Ordering::Relaxed);}
                #[cfg(test)]
                if method=="stage.delta" && rep_meta["done"]==true{handle.memo.deltas.fetch_add(1,Ordering::Relaxed);}
                let rep_payload = peerpack::restore_file(&held, &mut rep_meta, rep_payload)?;
                Some(Ok((rep_meta, rep_payload)))
            } else {
                Some(Err(
                    rep_meta["error"]
                        .as_str()
                        .unwrap_or("refused")
                        .to_string(),
                ))
            }
        }
        _ => {
            handle.pending_blob.lock().unwrap().remove(&id);
            None
        }
    }
}

/// Send one raw binary `TAG_BLOB` chunk over `/far/ws` v2 (zero base64, no 256 KiB RPC cap).
/// Returns `None` if no socket is open or the socket dropped before answering (caller falls back to HTTP).
pub async fn send_blob_chunk(
    home: &Path,
    link: &str,
    sha256: [u8; 32],
    offset: u64,
    total: u64,
    data: &[u8],
) -> Option<Result<(u64, bool), String>> {
    let handle = reg()
        .lock()
        .unwrap()
        .peers
        .get(&(home.to_path_buf(), link.to_string()))
        .cloned()?;
    let id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    handle.pending.lock().unwrap().insert(id, tx);
    let frame = encode_blob(id, sha256, offset, total, data);
    if handle.tx.send(frame).await.is_err() {
        handle.pending.lock().unwrap().remove(&id);
        return None;
    }
    let (code, body) = match tokio::time::timeout(REQ_TIMEOUT, rx).await {
        Ok(Ok(resp)) => resp,
        _ => {
            handle.pending.lock().unwrap().remove(&id);
            return None;
        }
    };
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if code != 200 {
        return Some(Err(v["error"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("the other machine did not take part of the file ({code})"))));
    }
    if v["ok"] != true {
        return Some(Err(v["error"]
            .as_str()
            .unwrap_or("the other machine refused part of the file")
            .to_string()));
    }
    let have = v["result"]["at"].as_u64().unwrap_or(offset + data.len() as u64);
    let done = v["result"]["done"].as_bool().unwrap_or(false);
    if done && handle.pack.load(Ordering::Acquire) && (512..=4<<20).contains(&total) {
        let sha = hex::encode(sha256);
        if let Some(bytes) = super::farblob_cache::get_mem(home, &sha) {
            handle.uploads.lock().unwrap().completed(sha, &bytes);
        }
    }
    Some(Ok((have, done)))
}

/// Push a raw binary/compressed op-sync batch (`TAG_OPS`) to a connected peer.
pub fn send_ops(home: &Path, link: &str, stream_id: u64, payload: &[u8]) -> bool {
    let handle = reg().lock().unwrap().peers.get(&(home.to_path_buf(), link.to_string())).cloned();
    handle.is_some_and(|h| h.tx.try_send(encode_ops(stream_id, payload)).is_ok())
}

/// Register the hub's incoming `TAG_OPS` handler (called with `(link, stream_id, payload)`).
pub fn register_ops_handler(home: &Path, handler: OpsHandler) {
    reg().lock().unwrap().ops_handlers.insert(home.to_path_buf(), handler);
}

/// Push a raw binary exec stream frame (`TAG_EXEC_STREAM`) to a connected peer.
pub fn send_exec_stream(home: &Path, link: &str, exec_id: u64, channel: u8, seq: u64, payload: &[u8]) -> bool {
    let handle = reg().lock().unwrap().peers.get(&(home.to_path_buf(), link.to_string())).cloned();
    handle.is_some_and(|h| h.tx.try_send(encode_exec_stream(exec_id, channel, seq, payload)).is_ok())
}

/// Register the hub's incoming `TAG_EXEC_STREAM` handler (called with `(link, exec_id, channel, seq, payload)`).
pub fn register_exec_handler(home: &Path, handler: ExecHandler) {
    reg().lock().unwrap().exec_handlers.insert(home.to_path_buf(), handler);
}

/// Broadcast `peer_draining` over every active `/far/ws` peer socket for `home` before a planned restart.
/// Called by `restarting::announce()` (never relies on rescue-only `guard/http.rs`).
pub fn announce_draining(home: &Path, reason: &str, build: &str, at_ms: u64, deadline_ms: u64) -> usize {
    let deadline_ms = deadline_ms.clamp(MIN_DRAIN_MS, MAX_DRAIN_MS);
    let bytes = encode_json(&json!({
        "k": "peer_draining",
        "reason": reason,
        "build": build,
        "at": at_ms,
        "deadline_ms": deadline_ms,
    }));
    let handles: Vec<Arc<PeerHandle>> = reg()
        .lock()
        .unwrap()
        .peers
        .iter()
        .filter(|((h, _), _)| h == home)
        .map(|(_, p)| p.clone())
        .collect();
    let mut sent = 0;
    for p in handles {
        if p.tx.try_send(bytes.clone()).is_ok() {
            sent += 1;
        }
    }
    sent
}

/// Broadcast this hub's updated `models` info JSON over every active `/far/ws` peer socket for `home`.
pub fn announce_models(home: &Path, models: &str) -> usize {
    if models.trim().is_empty() {
        return 0;
    }
    let bytes = encode_json(&json!({
        "k": "models",
        "models": models,
    }));
    let handles: Vec<Arc<PeerHandle>> = reg()
        .lock()
        .unwrap()
        .peers
        .iter()
        .filter(|((h, _), _)| h == home)
        .map(|(_, p)| p.clone())
        .collect();
    let mut sent = 0;
    for p in handles {
        if p.tx.try_send(bytes.clone()).is_ok() {
            sent += 1;
        }
    }
    sent
}

/// Whether `link` announced a planned restart (`peer_draining`) whose grace deadline has not yet expired.
pub fn is_draining(home: &Path, link: &str) -> bool {
    let mut r = reg().lock().unwrap();
    let key = (home.to_path_buf(), link.to_string());
    if let Some(d) = r.draining.get(&key) {
        if std::time::Instant::now() < d.until {
            return true;
        }
        r.draining.remove(&key);
    }
    false
}

/// Active draining metadata `(reason, build, remaining_ms)` for `link`, if within its planned-restart grace window.
pub fn drain_info(home: &Path, link: &str) -> Option<(String, String, u64)> {
    let mut r = reg().lock().unwrap();
    let key = (home.to_path_buf(), link.to_string());
    let now = std::time::Instant::now();
    if let Some(d) = r.draining.get(&key) {
        if now < d.until {
            let rem = d.until.saturating_duration_since(now).as_millis() as u64;
            return Some((d.reason.clone(), d.build.clone(), rem));
        }
        r.draining.remove(&key);
    }
    None
}

#[cfg(test)]
pub(crate) fn set_draining_for_test(home: &Path, link: &str, reason: &str, build: &str, dur: Duration) {
    reg().lock().unwrap().draining.insert(
        (home.to_path_buf(), link.to_string()),
        DrainState {
            reason: reason.to_string(),
            build: build.to_string(),
            until: std::time::Instant::now() + dur,
        },
    );
    super::bump_enrich_state();
}

/// Accept an inbound `/far/ws` WebSocket upgrade on the hub's HTTP listener.
pub async fn accept(hub: Arc<Hub>, mut s: TcpStream, req: Req, head_len: usize) -> anyhow::Result<()> {
    let sync = reg().lock().unwrap().syncs.get(&hub.cfg.home).cloned();
    let Some(sync) = sync else {
        reject(&mut s, head_len, "503 Service Unavailable", "far sync not ready").await?;
        return Ok(());
    };
    if crate::copy::on() {
        reject(&mut s, head_len, "403 Forbidden", "a hub on a copied log does not take /far/ws").await?;
        return Ok(());
    }
    let preq = super::peerhttp::PeerRoutes::preq(&req);
    let link = match sync.peering.signed_in("far-ws", &preq) {
        Ok(p) => p,
        Err(reply) => {
            reject(&mut s, head_len, reply.status, &String::from_utf8_lossy(&reply.body)).await?;
            return Ok(());
        }
    };
    if !sync.own(&link) {
        reject(&mut s, head_len, "403 Forbidden", "only the owner's own machines may open /far/ws").await?;
        return Ok(());
    }
    let _ = s.set_nodelay(true);
    let ws = tokio_tungstenite::accept_async_with_config(s, Some(ws_config())).await?;
    run_session(hub, sync, link, ws).await;
    Ok(())
}

fn ws_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    let mut cfg = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
    // Allow 16 MiB decoded/raw payloads plus binary blob metadata header.
    cfg.max_message_size = Some(MAX_DECODED + MAX_BLOB_META + 64);
    cfg.max_frame_size = Some(MAX_DECODED + MAX_BLOB_META + 64);
    cfg
}

async fn reject(s: &mut TcpStream, head_len: usize, status: &str, body: &str) -> anyhow::Result<()> {
    use tokio::io::AsyncReadExt;
    let mut sink = vec![0u8; head_len];
    s.read_exact(&mut sink).await?;
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(resp.as_bytes()).await?;
    s.shutdown().await.ok();
    Ok(())
}

/// Establish an outbound `/far/ws` connection to an `http://` or `https://` linked owner peer.
/// Uses `rustls` WSS (webpki + native roots) for `https://` peers such as Tailscale Serve and Cloud Hubs.
pub async fn connect_outbound(
    hub: Arc<Hub>,
    sync: Arc<FarSync>,
    link: String,
    url: String,
) -> anyhow::Result<()> {
    connect_outbound_with(hub, sync, link, url, None).await
}

async fn connect_outbound_with(
    hub: Arc<Hub>,
    sync: Arc<FarSync>,
    link: String,
    url: String,
    tls_override: Option<Arc<rustls::ClientConfig>>,
) -> anyhow::Result<()> {
    if crate::copy::on() || !is_dialable_url(&url) {
        return Ok(());
    }
    let secret = botnet::peer_secret(&hub.cfg.home, &link);
    if secret.is_empty() {
        return Ok(());
    }
    let Some((ws_url, is_tls)) = ws_url_for(&url) else {
        return Ok(());
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let ts = next_ws_ts(&hub.cfg.home, &link, now);
    let sig = sign::header(&secret, ts, "");
    let req = {
        let mut req = ws_url.into_client_request()?;
        req.headers_mut()
            .insert("X-Backplane-Peer", HeaderValue::from_str(&link)?);
        req.headers_mut()
            .insert("X-Backplane-Timestamp", HeaderValue::from_str(&ts.to_string())?);
        req.headers_mut()
            .insert("X-Backplane-Signature", HeaderValue::from_str(&sig)?);
        req
    };
    let host = req
        .uri()
        .host()
        .ok_or_else(|| anyhow::anyhow!("peerws: missing host in {url}"))?
        .trim_start_matches('[')
        .trim_end_matches(']');
    let port = req.uri().port_u16().unwrap_or(if is_tls { 443 } else { 80 });
    let tcp = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect((host, port))).await??;
    let _ = tcp.set_nodelay(true);
    let connector = if is_tls {
        Connector::Rustls(tls_override.unwrap_or_else(default_tls_config))
    } else {
        Connector::Plain
    };
    let (ws, _) = tokio::time::timeout(
        Duration::from_secs(10),
        tokio_tungstenite::client_async_tls_with_config(req, tcp, Some(ws_config()), Some(connector)),
    )
    .await??;
    if connected(&hub.cfg.home, &link) {
        return Ok(());
    }
    run_session(hub, sync, link, ws).await;
    Ok(())
}

async fn run_session<S>(hub: Arc<Hub>, sync: Arc<FarSync>, link: String, ws: WebSocketStream<S>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(256);
    let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<(u16, String)>>>> = Default::default();
    let pending_blob: Arc<Mutex<HashMap<u64, oneshot::Sender<(Value, Vec<u8>)>>>> = Default::default();
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let req_sem = Arc::new(Semaphore::new(MAX_INFLIGHT_REQ));
    let writer_shutdown = shutdown_tx.clone();
    let negotiated = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let handle = Arc::new(PeerHandle {
        pack: negotiated.clone(),
        memo: Arc::default(),
        uploads: Mutex::default(),
        tx: tx.clone(),
        pending: pending.clone(),
        pending_blob: pending_blob.clone(),
        shutdown_tx,
    });
    // Immediately announce our version, commit, wire protocol range, log.read/log.write levels,
    // supported peer features, and current Uberbot ownership generation on the handshake.
    let log_write = crate::update::log_level::load(&hub.cfg.home)
        .map_or(crate::update::log_level::LOG_WRITE_DEFAULT, |l| l.write_level);
    let reclaim_epoch = super::homemove::current_reclaim_epoch(&hub).await;
    let holds_uber = !super::homemove::uber(&hub).await.is_empty();
    // Queue the legacy hello before any producer can see this handle.
    let _ = tx.try_send(encode_json(&json!({
        "k": "hello",
        "version": hub.cfg.version,
        "commit": hub.cfg.commit,
        "features": super::peerver::PEER_FEATURES,
        "proto": {"min": super::peerver::PROTO_MIN, "max": super::peerver::PROTO_MAX},
        "log": {"read": crate::update::log_level::LOG_READ_MAX, "write": log_write},
        "reclaim_epoch": reclaim_epoch,
        "holds_uber": holds_uber,
        "models": crate::settings::models::info(),
    })));

    let key = (hub.cfg.home.clone(), link.clone());
    {
        let mut r = reg().lock().unwrap();
        if r.draining.remove(&key).is_some() {
            super::bump_enrich_state();
        }
        if let Some(prev) = r.peers.insert(key.clone(), handle.clone()) {
            let _ = prev.shutdown_tx.send(true);
        }
    }
    hub.mirrors().set_away(&link, false);
    hub.mirrors().publish(&hub).await;

    // Scope negotiation and both dictionaries to this socket. A still-cached
    // peerver entry may refer to a previous connection or a newer build.
    let outgoing = negotiated.clone();
    let mut decoder = peerpack::History::default();
    let mut received_hello = false;
    let writer = tokio::spawn(async move {
        let mut encoder = peerpack::History::default();
        let mut ready = Vec::with_capacity(peerpack::BATCH);
        let mut ping = tokio::time::interval(Duration::from_secs(super::quiet::PING));
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                count = rx.recv_many(&mut ready, peerpack::BATCH) => {
                    if count == 0 { break }
                    let mut sent = 0;
                    while sent < count {
                        let (b, n) = if outgoing.load(Ordering::Acquire) {
                            encoder.next(&mut ready[sent..])
                        } else {
                            (std::mem::take(&mut ready[sent]), 1)
                        };
                        if !matches!(tokio::time::timeout(WRITE_TIMEOUT, sink.send(Message::Binary(b))).await, Ok(Ok(()))) {
                            let _ = writer_shutdown.send(true);
                            return
                        }
                        sent += n;
                    }
                    ready.clear();
                }
                _ = ping.tick() => {
                    if !matches!(tokio::time::timeout(WRITE_TIMEOUT, sink.send(Message::Ping(Vec::new()))).await, Ok(Ok(()))) { break }
                }
            }
        }
        let _ = writer_shutdown.send(true);
    });

    // Apply incoming `TAG_FAR_DELTA` data batches in strict wire order so multi-page pipelined
    // streams never race on `tokio::spawn` and trigger spurious gap re-requests.
    let (delta_tx, mut delta_rx) = mpsc::unbounded_channel::<super::farprefetch::DeltaFrame>();
    let delta_worker = {
        let (h2, s2, l2) = (hub.clone(), sync.clone(), link.clone());
        tokio::spawn(async move {
            while let Some(delta) = delta_rx.recv().await {
                super::farprefetch::handle_delta_frame(&h2, &s2, &l2, delta).await;
            }
        })
    };

    let mut last_rx = tokio::time::Instant::now();
    loop {
        let msg = tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() { break }
                continue
            }
            _ = tokio::time::sleep_until(last_rx + IDLE_TIMEOUT) => {
                break
            }
            next = stream.next() => match next {
                Some(Ok(m)) => {
                    last_rx = tokio::time::Instant::now();
                    m
                }
                Some(Err(_)) | None => break,
            }
        };
        match msg {
            Message::Binary(data) => {
                let frames = if data.first() == Some(&peerpack::TAG) {
                    #[cfg(test)]
                    peerpack::observe(&data,&handle.memo);
                    if !negotiated.load(Ordering::Acquire) { break }
                    // A missing dictionary entry or cursor gap requires a fresh
                    // session. Never try to use the next patch against stale data.
                    let Some(frames) = decoder.decode(&data) else { break };
                    frames
                } else {
                    let Some(f) = decode_frame(&data) else { continue };
                    vec![f]
                };
                for frame in frames {
                    match frame {
                        Frame::Json(v) => match v["k"].as_str().unwrap_or("") {
                            "mesh_changed" if negotiated.load(Ordering::Acquire) => {
                                handle.memo.invalidate(super::quiet::Poll::Mesh);
                                hub.quiet.mesh.notify_one();
                            }
                            "hello" => {
                                // A second hello may update the advertised models. The codec
                                // cannot change while there are in-flight frames.
                                if !received_hello {
                                    received_hello = true;
                                    if peerpack::offered(&v) {
                                        if let Some(version) = v["version"].as_str().and_then(super::quiet::version) {
                                            let _ = handle.memo.version.set(version);
                                        }
                                        // Publish the version with the negotiated socket.
                                        negotiated.store(true, Ordering::Release);
                                        hub.quiet.connected();
                                    }
                                }
                                super::peerver::record_json(&hub.cfg.home, &link, &v);
                                if let Some(m) = v["models"].as_str().filter(|s| !s.is_empty()) {
                                    if hub.mirrors().set_models(&link, m) {
                                        hub.mirrors().publish(&hub).await;
                                    }
                                }
                                super::farblob_cache::invalidate_link(&hub.cfg.home, &link);
                                super::farfiles::invalidate_link(&link);
                                super::farwatch::on_peer_connected(&hub.cfg.home, &link);
                                super::farview::on_peer_connected(&hub, &link);
                                super::homemove::on_peer_connected(&hub, &link, &v);
                                hub.far_peer_connected(&link);
                                if super::farprefetch::supports_delta(&hub.cfg.home, &link) {
                                    let _ = super::farprefetch::request_sync_now(&hub.cfg.home, &sync.store, &link);
                                }
                                hub.bump_views();
                            }
                            "req" => {
                                let id = v["id"].as_u64().unwrap_or(0);
                                let path = v["path"].as_str().unwrap_or("").to_string();
                                let body = v["body"].as_str().unwrap_or("").to_string();
                                let Ok(permit) = req_sem.clone().try_acquire_owned() else {
                                    let rep = encode_json(&json!({"k":"rep","id":id,"code":503,"body":"peer busy"}));
                                    let _ = tx.try_send(rep);
                                    continue;
                                };
                                let (h2, s2, l2, tx2) = (hub.clone(), sync.clone(), link.clone(), tx.clone());
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let (code, resp_body) = dispatch_req(&s2, &h2, &l2, &path, body.as_bytes()).await;
                                    let rep = encode_json(&json!({"k":"rep","id":id,"code":code,"body":resp_body}));
                                    let _ = tx2.send(rep).await;
                                });
                            }
                            "rep" => {
                                let id = v["id"].as_u64().unwrap_or(0);
                                let code = v["code"].as_u64().unwrap_or(0) as u16;
                                let body = v["body"].as_str().unwrap_or("").to_string();
                                if let Some(waiter) = pending.lock().unwrap().remove(&id) {
                                    let _ = waiter.send((code, body));
                                }
                            }
                            "live" => {
                                let th = v["thread"].as_str().unwrap_or("");
                                let txt = v["text"].as_str().unwrap_or("");
                                if !th.is_empty() && !txt.is_empty() && sync.own(&link) {
                                    let _ = hub.live_delta(&far::id(&link, th), txt).await;
                                }
                            }
                            // the design files of a project there changed (net/farwatch.rs): a mirror here pulls and reloads its editor
                            "design" => {
                                if sync.own(&link) {
                                    super::farwatch::notice(&hub.cfg.home, &link, &v);
                                }
                            }
                            "live_end" => {
                                let th = v["thread"].as_str().unwrap_or("");
                                if !th.is_empty() && sync.own(&link) {
                                    super::farblob_cache::invalidate_thread(&hub.cfg.home, &link, th);
                                    super::farfiles::invalidate_thread(&link, th);
                                    let _ = hub.live_end(&far::id(&link, th)).await;
                                }
                            }
                            "browser_shot" => {
                                let bot = v["bot"].as_str().unwrap_or("");
                                if !bot.is_empty() && !far::is(bot) && sync.own(&link) {
                                    hub.push_all(&json!({"t":"shot","bot": far::id(&link, bot), "n": v.get("n").cloned().unwrap_or(json!(0))}));
                                }
                            }
                            "models" => {
                                if sync.own(&link) {
                                    if let Some(m) = v["models"].as_str().filter(|s| !s.is_empty()) {
                                        if hub.mirrors().set_models(&link, m) {
                                            hub.mirrors().publish(&hub).await;
                                            hub.bump_views();
                                        }
                                    }
                                }
                            }
                            "peer_draining" => {
                                if sync.own(&link) {
                                    let reason = v["reason"].as_str().unwrap_or("restart").to_string();
                                    let build = v["build"].as_str().unwrap_or("").to_string();
                                    let deadline_ms = v["deadline_ms"]
                                        .as_u64()
                                        .unwrap_or(DEFAULT_DRAIN_MS)
                                        .clamp(MIN_DRAIN_MS, MAX_DRAIN_MS);
                                    reg().lock().unwrap().draining.insert(
                                        key.clone(),
                                        DrainState {
                                            reason,
                                            build,
                                            until: std::time::Instant::now() + Duration::from_millis(deadline_ms),
                                        },
                                    );
                                    super::bump_enrich_state();
                                    hub.bump_views();
                                }
                            }
                            _ => {}
                        },
                        Frame::VRaw(sub, bytes) => {
                            if sync.own(&link) {
                                if hub.is_attached(sub) && hub.far_watching(sub, &link) {
                                    hub.push_raw(sub, bytes);
                                } else {
                                    let (h2, l2) = (hub.clone(), link.clone());
                                    tokio::spawn(async move {
                                        let _ = h2.far_raw(&l2, "viewer.drop", &json!({"sub": sub})).await;
                                    });
                                }
                            }
                        }
                        Frame::VJson(sub, mut j) => {
                            if sync.own(&link) {
                                if hub.is_attached(sub) && hub.far_watching(sub, &link) {
                                    if j["t"] == "term" {
                                        if let Some(t) = j["thread"].as_str().filter(|t| !far::is(t)).map(|t| far::id(&link, t)) {
                                            j["thread"] = Value::String(t);
                                        }
                                    }
                                    hub.push(sub, j);
                                } else {
                                    let (h2, l2) = (hub.clone(), link.clone());
                                    tokio::spawn(async move {
                                        let _ = h2.far_raw(&l2, "viewer.drop", &json!({"sub": sub})).await;
                                    });
                                }
                            }
                        }
                        Frame::Blob {
                            req_id,
                            sha256,
                            offset,
                            total,
                            data,
                        } => {
                            if !sync.own(&link) {
                                let rep = encode_json(&json!({"k":"rep","id":req_id,"code":403,"body":json!({"ok":false,"error":"forbidden"}).to_string()}));
                                let _ = tx.try_send(rep);
                                continue;
                            }
                            let Ok(permit) = req_sem.clone().try_acquire_owned() else {
                                let rep = encode_json(&json!({"k":"rep","id":req_id,"code":503,"body":json!({"ok":false,"error":"peer busy"}).to_string()}));
                                let _ = tx.try_send(rep);
                                continue;
                            };
                            let (home2, link2, tx2) = (hub.cfg.home.clone(), link.clone(), tx.clone());
                            let sha_hex = hex::encode(sha256);
                            tokio::spawn(async move {
                                let _permit = permit;
                                let res = tokio::task::spawn_blocking(move || {
                                    super::farblob::put_raw(&home2, &link2, &sha_hex, offset, total, &data)
                                })
                                .await;
                                let (code, body) = match res {
                                    Ok(Ok((have, done))) => (200u16, json!({"ok":true,"result":{"at":have,"done":done}}).to_string()),
                                    Ok(Err((e, have))) => (200u16, json!({"ok":false,"error":e,"at":have}).to_string()),
                                    Err(_) => (500u16, json!({"ok":false,"error":"stage failed"}).to_string()),
                                };
                                let rep = encode_json(&json!({"k":"rep","id":req_id,"code":code,"body":body}));
                                let _ = tx2.send(rep).await;
                            });
                        }
                        Frame::BlobRpc {
                            kind,
                            req_id,
                            meta,
                            payload,
                        } => match kind {
                            BLOB_RPC_REQ => {
                                if !sync.own(&link) {
                                    let rep = encode_blob_rpc(BLOB_RPC_REP, req_id, &json!({"ok":false,"error":"forbidden"}), &[]);
                                    let _ = tx.try_send(rep);
                                    continue;
                                }
                                let Ok(permit) = req_sem.clone().try_acquire_owned() else {
                                    let rep = encode_blob_rpc(BLOB_RPC_REP, req_id, &json!({"ok":false,"error":"peer busy"}), &[]);
                                    let _ = tx.try_send(rep);
                                    continue;
                                };
                                let (h2, s2, l2, tx2) = (hub.clone(), sync.clone(), link.clone(), tx.clone());
                                let pack = negotiated.load(Ordering::Acquire);
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let (mut rep_meta, rep_payload) =
                                        super::farblob::dispatch_blob_rpc(&s2, &h2, &l2, &meta, payload).await;
                                    let payload = if pack {
                                        peerpack::file_reply(&meta, &mut rep_meta, &rep_payload)
                                    } else {
                                        &rep_payload
                                    };
                                    let rep = encode_blob_rpc_with(BLOB_RPC_REP, req_id, &rep_meta, payload,pack);
                                    let _ = tx2.send(rep).await;
                                });
                            }
                            BLOB_RPC_REP => {
                                if let Some(waiter) = pending_blob.lock().unwrap().remove(&req_id) {
                                    let _ = waiter.send((meta, payload));
                                }
                            }
                            _ => {}
                        },
                        Frame::Ops { stream_id, payload } => {
                            if sync.own(&link) {
                                let handler = reg().lock().unwrap().ops_handlers.get(&hub.cfg.home).cloned();
                                if let Some(h) = handler {
                                    h(&link, stream_id, payload);
                                }
                            }
                        }
                        Frame::ExecStream {
                            exec_id,
                            channel,
                            seq,
                            payload,
                        } => {
                            if sync.own(&link) {
                                let handler = reg().lock().unwrap().exec_handlers.get(&hub.cfg.home).cloned();
                                if let Some(h) = handler {
                                    h(&link, exec_id, channel, seq, payload);
                                }
                            }
                        }
                        Frame::FarDelta(delta) => {
                            if delta.is_req() || delta.is_ack() {
                                let (h2, s2, l2) = (hub.clone(), sync.clone(), link.clone());
                                tokio::spawn(async move {
                                    super::farprefetch::handle_delta_frame(&h2, &s2, &l2, delta).await;
                                });
                            } else {
                                let _ = delta_tx.send(delta);
                            }
                        }
                    }
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    writer.abort();
    drop(delta_tx);
    delta_worker.abort();
    // Only remove our own handle (a newer reconnect may have already replaced it).
    let removed_active = {
        let mut r = reg().lock().unwrap();
        if r.peers.get(&key).is_some_and(|p| Arc::ptr_eq(p, &handle)) {
            r.peers.remove(&key);
            true
        } else {
            false
        }
    };
    // Fail any in-flight callers immediately so they can retry/fallback cleanly.
    pending.lock().unwrap().clear();
    pending_blob.lock().unwrap().clear();
    if removed_active {
        super::farview::peer_lost(&hub, &link).await;
        hub.far_peer_disconnected(&link);
    }
    let _ = RECONNECT_MAX;
}

async fn dispatch_req(
    sync: &Arc<FarSync>,
    hub: &Arc<Hub>,
    link: &str,
    path: &str,
    body: &[u8],
) -> (u16, String) {
    if body.len() > MAX_RPC_BODY {
        return (413, "at most 256 KB".to_string());
    }
    let reply = match path {
        "/far/rpc" => super::rpc::serve_authenticated(crate::copy::on(), sync, hub, link, body).await,
        "/far/push" => sync.push_authenticated(hub, link, body).await,
        "/far/log" => sync.log_authenticated(hub, link, body).await,
        _ => crate::api::HttpReply::text("404 Not Found", "not found"),
    };
    let code = reply
        .status
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(500);
    (code, String::from_utf8_lossy(&reply.body).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dial_round_is_never_shorter_than_before_and_differs_from_round_to_round() {
        assert_eq!(dial_pause([0, 0]), DIAL_EVERY);
        let all: std::collections::BTreeSet<Duration> = (0..=u16::MAX).map(|n| dial_pause(n.to_le_bytes())).collect();
        assert_eq!(all.first(), Some(&DIAL_EVERY));
        assert_eq!(all.last(), Some(&(DIAL_EVERY + Duration::from_millis(DIAL_JITTER_MS))));
        // every millisecond of the spread can come up: two hubs that collided are back in step only by a 1-in-2001 draw
        assert_eq!(all.len() as u64, DIAL_JITTER_MS + 1);
        // and the reconnect floor still holds for a link that was just dialed
        assert!(DIAL_EVERY >= RECONNECT_MIN);
    }

    #[test]
    fn binary_frames_round_trip_small_compressed_and_viewer_raw() {
        let small = json!({"k":"live","thread":"t1","text":"hi"});
        let enc_s = encode_json(&small);
        assert_eq!(enc_s[0], TAG_JSON);
        match decode_frame(&enc_s).unwrap() {
            Frame::Json(v) => assert_eq!(v, small),
            other => panic!("expected json, got {other:?}"),
        }

        let big = json!({"k":"rep","id":7,"code":200,"body":"hello world ".repeat(80)});
        let enc_b = encode_json(&big);
        assert_eq!(enc_b[0], TAG_JSON_Z);
        assert!(enc_b.len() < big.to_string().len() / 4, "compressed well: {}", enc_b.len());
        match decode_frame(&enc_b).unwrap() {
            Frame::Json(v) => assert_eq!(v, big),
            other => panic!("expected json, got {other:?}"),
        }

        let payload = vec![0xde, 0xad, 0xbe, 0xef, 1, 2, 3];
        let enc_r = encode_vraw(42, &payload);
        assert_eq!(enc_r[0], TAG_VRAW);
        match decode_frame(&enc_r).unwrap() {
            Frame::VRaw(sub, b) => {
                assert_eq!(sub, 42);
                assert_eq!(b, payload);
            }
            other => panic!("expected vraw, got {other:?}"),
        }
    }

    #[test]
    fn blob_rpc_frames_round_trip_adaptive_compression_and_reject_bombs() {
        // 1. Compressible diff/KiCad text shrinks dramatically with BLOB_RPC_FLAG_DEFLATE
        let diff_text = "diff --git a/src/main.rs b/src/main.rs\n+    println!(\"hello\");\n".repeat(200);
        let meta = json!({"ok": true, "size": diff_text.len(), "etag": "\"abc\""});
        let enc_z = encode_blob_rpc(BLOB_RPC_REP, 99, &meta, diff_text.as_bytes());
        assert_eq!(enc_z[0], TAG_BLOB_RPC);
        assert_eq!(enc_z[2] & BLOB_RPC_FLAG_DEFLATE, BLOB_RPC_FLAG_DEFLATE, "compressible text uses deflate");
        assert!(enc_z.len() < diff_text.len() / 5, "compressed well: {} vs {}", enc_z.len(), diff_text.len());
        match decode_frame(&enc_z).unwrap() {
            Frame::BlobRpc { kind, req_id, meta: m, payload } => {
                assert_eq!(kind, BLOB_RPC_REP);
                assert_eq!(req_id, 99);
                assert_eq!(m, meta);
                assert_eq!(payload, diff_text.as_bytes());
            }
            other => panic!("expected BlobRpc, got {other:?}"),
        }

        // 2. Already-compressed PNG skips deflate (zero wasted CPU)
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend((0..2048).map(|i| ((i * 73 + 19) % 251) as u8));
        let enc_png = encode_blob_rpc(BLOB_RPC_REP, 100, &meta, &png);
        assert_eq!(enc_png[0], TAG_BLOB_RPC);
        assert_eq!(enc_png[2] & BLOB_RPC_FLAG_DEFLATE, 0, "PNG skips deflate");
        match decode_frame(&enc_png).unwrap() {
            Frame::BlobRpc { payload, .. } => assert_eq!(payload, png),
            other => panic!("expected BlobRpc, got {other:?}"),
        }

        // 3. Truncated / oversized meta_len / decompression bomb are rejected cleanly
        assert!(decode_frame(&[TAG_BLOB_RPC, 1, 0, 0]).is_none());
        let mut bad_meta = vec![TAG_BLOB_RPC, BLOB_RPC_REQ, 0];
        bad_meta.extend_from_slice(&1u64.to_be_bytes());
        bad_meta.extend_from_slice(&((MAX_BLOB_META as u32) + 1).to_be_bytes());
        assert!(decode_frame(&bad_meta).is_none());
    }

    // Use the actual session writer and reader on both sides of a reconnect.
    // An old process can replace an upgraded one on the same paired machine.
    #[tokio::test]
    async fn peerpack_reconnect_does_not_inherit_features_or_history() {
        use crate::net::{farstore::FarStore, peering::tests::{know, link_by_code, node_extra}};
        use tokio_tungstenite::tungstenite::protocol::Role;

        let a = node_extra("pack-reconnect-a", false, false, None).await;
        let b = node_extra("pack-reconnect-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link = link_by_code(&b, &a).await;
        let sync = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let exchange = async {
            for (pass,pack) in [false,true,false,true,true].into_iter().enumerate() {
                let (x, y) = tokio::io::duplex(256 << 10);
                let server = WebSocketStream::from_raw_socket(x, Role::Server, None).await;
                let mut peer = WebSocketStream::from_raw_socket(y, Role::Client, None).await;
                let run = tokio::spawn(run_session(a.hub.clone(), sync.clone(), link.clone(), server));
                let mut features = vec!["peerwsV2"];
                if pack { features.push(peerpack::FEATURE); }
                let hello = json!({"k":"hello","proto":{"min":1,"max":2},"features":features});
                peer.send(Message::Binary(encode_json(&hello))).await.unwrap();
                let mut rx = peerpack::History::default();
                let mut saw_hello = false;
                // A request after the hello acts as an ordering barrier.
                let req = json!({"k":"req","id":31,"path":"/no-such-path","body":""});
                peer.send(Message::Binary(encode_json(&req))).await.unwrap();
                let live = json!({"k":"live","thread":"t1","text":"after hello"});
                loop {
                    let Message::Binary(bytes) = peer.next().await.unwrap().unwrap() else { continue };
                    let packed = bytes[0] == peerpack::TAG;
                    assert!(!packed || (saw_hello && pack));
                    let frames = if packed { rx.decode(&bytes).unwrap() } else { vec![decode_frame(&bytes).unwrap()] };
                    let Some(Frame::Json(v)) = frames.first() else { continue };
                    if v["k"] == "hello" {
                        assert!(peerpack::offered(v));
                        saw_hello = true;
                    } else if v["k"] == "rep" && v["id"] == 31 {
                        assert!(saw_hello);
                        assert!(send_json(&a.home, &link, &live));
                    } else if *v == live {
                        assert_eq!(packed, pack);
                        break;
                    }
                }
                // A gap on a negotiated socket or an unoffered tag on an
                // older socket both cause a disconnect before any dispatch.
                let bad=match pass{
                    3=>vec![peerpack::TAG,0,0x64,255],
                    4=>vec![peerpack::TAG,0,0xff],
                    _=>vec![peerpack::TAG,1,0]
                };
                peer.send(Message::Binary(bad)).await.unwrap();
                run.await.unwrap();
                assert!(!connected(&a.home, &link));
            }
        };
        tokio::time::timeout(Duration::from_secs(10), exchange).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_hubs_exchange_rpc_and_live_deltas_over_persistent_far_ws() {
        use crate::net::{
            farstore::FarStore,
            peering::tests::{know, link_by_code, node_extra},
        };

        let a = node_extra("peerws-a", false, false, None).await;
        let b = node_extra("peerws-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link_id = link_by_code(&b, &a).await;

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        a.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sa.clone(), false)));
        b.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sb.clone(), false)));
        start(&a.hub, sa.clone());
        start(&b.hub, sb.clone());

        // Serve Hub B's wire listener (supports /far/ws upgrade)
        let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_b = lb.local_addr().unwrap().port();
        let url_b = format!("http://127.0.0.1:{port_b}");
        let hb_srv = b.hub.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = lb.accept().await else { break };
                let h = hb_srv.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });

        // Connect Hub A -> Hub B over /far/ws
        let ha_c = a.hub.clone();
        let sa_c = sa.clone();
        let l_c = link_id.clone();
        let u_c = url_b.clone();
        let conn = tokio::spawn(async move {
            let _ = connect_outbound(ha_c, sa_c, l_c, u_c).await;
        });

        for _ in 0..50 {
            if connected(&a.home, &link_id) && connected(&b.home, &link_id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert!(connected(&a.home, &link_id) && connected(&b.home, &link_id), "both hubs hold persistent /far/ws");

        // 1. RPC over /far/ws (zero curl!): A calls home.state on B
        let (code, body) = call(&a.home, &link_id, "/far/rpc", &json!({"id":0,"m":"home.state","p":{}}).to_string())
            .await
            .expect("call went over /far/ws");
        assert_eq!(code, 200, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["ok"], true, "{v}");

        // 2. Live streamed delta from B arrives on A as `<link>~t1` in 0 RTT!
        let mut rx_a = a.hub.frames.subscribe();
        b.hub.live_delta("t1", "hello from B").await.unwrap();
        let mut got_delta = false;
        for _ in 0..20 {
            if let Ok(Ok(f)) = tokio::time::timeout(Duration::from_millis(200), rx_a.recv()).await {
                if f["t"] == "delta" && f["thread"] == format!("{link_id}~t1") && f["text"] == "hello from B" {
                    got_delta = true;
                    break;
                }
            }
        }
        assert!(got_delta, "A received live streamed delta from B over /far/ws");

        // 3. Oversized /far/rpc payload (> 256 KB) is rejected with 413 without breaking the socket.
        let huge = "x".repeat(MAX_RPC_BODY + 16);
        let (code413, _) = call(&a.home, &link_id, "/far/rpc", &huge)
            .await
            .expect("oversized call answered 413");
        assert_eq!(code413, 413);

        // 4. v2 binary frames: TAG_BLOB stages > 256 KiB raw binary with zero base64.
        for _ in 0..50 {
            if supports_v2(&a.home, &link_id) && supports_v2(&b.home, &link_id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(supports_v2(&a.home, &link_id), "A negotiated peerwsV2 with B");
        let peer_info = super::super::peerver::get(&a.home, &link_id).expect("peerver recorded hello");
        assert_eq!(peer_info.log_read, crate::update::log_level::LOG_READ_MAX);
        assert_eq!(peer_info.log_write, crate::update::log_level::LOG_WRITE_DEFAULT);
        assert_eq!((peer_info.proto_min, peer_info.proto_max), (super::super::peerver::PROTO_MIN, super::super::peerver::PROTO_MAX));
        assert!(peer_info.features.iter().any(|f| f == "peerModels"), "hello advertises peerModels");
        assert!(peer_info.features.iter().any(|f| f == peerpack::FEATURE));
        for home in [&a.home, &b.home] {
            assert!(reg().lock().unwrap().peers[&(home.to_path_buf(), link_id.clone())].pack.load(Ordering::Acquire));
        }
        let stats=memo(&a.home,&link_id).unwrap();
        let epoch=super::super::feed::epoch_of("test",1,1);
        let items=(1..=96).map(|n| super::super::far::Item{n,c:json!({"$":"ProjectCreated","id":format!("p{n}"),"title":format!("Project {n}"),"root":format!("/work/p{n}"),"at":n})}).collect();
        let page=super::super::farprefetch::DeltaFrame{flags:0,epoch:epoch.clone(),since_seq:0,to_seq:96,items};
        assert!(send_raw(&b.home,&link_id,super::super::farprefetch::encode_delta(&page)));
        for n in 97..=104{
            let item=super::super::far::Item{n,c:json!({"$":"ThreadRenamed","id":format!("t{n}"),"title":format!("A long title with shared words for the next thread {}", "review ".repeat(n as usize-95)),"at":n})};
            let d=super::super::farprefetch::DeltaFrame{flags:0,epoch:epoch.clone(),since_seq:n-1,to_seq:n,items:vec![item]};
            assert!(send_raw(&b.home,&link_id,super::super::farprefetch::encode_delta(&d)));
        }
        tokio::time::timeout(Duration::from_secs(10),async{
            while sa.store.head(&link_id)!=104{tokio::time::sleep(Duration::from_millis(10)).await}
        }).await.unwrap();
        assert_eq!(sa.store.epoch(&link_id),epoch);
        assert!(stats.tables.load(Ordering::Relaxed)>0);
        // Require a continuation block (low length bit clear) on the
        // actual authenticated socket, not just multiple standalone streams.
        for i in 0..5{
            let padding=format!("{}-{i}", "continuity check ".repeat(40+i*7));
            let data=json!({"id":i,"m":"home.state","p":{"extra":padding}}).to_string();
            let (code,_)=call(&b.home,&link_id,"/far/rpc",&data).await.unwrap();
            assert_eq!(code,200);
        }
        assert!(stats.streams.load(Ordering::Relaxed)>0);
        // Two identical outer requests still execute separately with distinct IDs.
        for _ in 0..2 {
            let second = call(&a.home, &link_id, "/far/rpc", &json!({"id":0,"m":"home.state","p":{}}).to_string()).await.unwrap();
            assert_eq!(second.0, 200);
            assert_eq!(serde_json::from_str::<Value>(&second.1).unwrap()["ok"], true);
        }
        assert!(a.hub.mirrors().models(&link_id).is_some(), "hello populated peer models on A");
        assert!(b.hub.mirrors().models(&link_id).is_some(), "hello populated peer models on B");

        // 4a. Live `models` push via announce_models updates the peer's cached models over /far/ws.
        let pushed_models = json!({
            "probed": true,
            "claude": [],
            "codex": ["gpt-6.1-sol"],
            "about": {
                "claude": {"cli": "", "labels": {}},
                "codex": {"cli": "codex-cli 0.170.0", "labels": {"gpt-6.1-sol": "GPT-6.1-Sol"}}
            }
        }).to_string();
        assert_eq!(announce_models(&b.home, &pushed_models), 1, "B announced updated models to A");
        let mut synced = false;
        for _ in 0..50 {
            if a.hub.mirrors().models(&link_id).as_deref() == Some(pushed_models.as_str()) {
                synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(synced, "A received live models update from B over /far/ws");
        let blob_bytes: Vec<u8> = (0..(512 << 10)).map(|i| ((i * 73 + 19) % 251) as u8).collect();
        let sha_digest: [u8; 32] = {
            use sha2::Digest;
            sha2::Sha256::digest(&blob_bytes).into()
        };
        let sha_hex = hex::encode(sha_digest);
        let res = send_blob_chunk(&a.home, &link_id, sha_digest, 0, blob_bytes.len() as u64, &blob_bytes)
            .await
            .expect("TAG_BLOB delivered over /far/ws")
            .expect("TAG_BLOB staged cleanly");
        assert_eq!(res, (blob_bytes.len() as u64, true));
        assert_eq!(
            super::super::farblob::staged(&b.home, &link_id, &sha_hex).as_deref(),
            Some(blob_bytes.as_slice()),
            "B staged exact 512 KiB raw binary blob with zero base64"
        );

        // 4b. End-to-end farblob::upload() with a > 1 MiB multi-chunk payload over /far/ws v2 TAG_BLOB.
        let big_blob: Vec<u8> = (0..((1 << 20) + (256 << 10)))
            .map(|i| ((i * 131 + 7) % 251) as u8)
            .collect();
        let big_sha = super::super::farblob::upload(&a.hub, &link_id, &big_blob)
            .await
            .expect("multi-chunk > 1 MiB farblob::upload succeeded over /far/ws v2");
        assert_eq!(
            super::super::farblob::staged(&b.home, &link_id, &big_sha).as_deref(),
            Some(big_blob.as_slice()),
            "B staged exact 1.25 MiB multi-chunk blob via farblob::upload"
        );

        // 5. TAG_OPS and TAG_EXEC_STREAM dispatch to registered handlers.
        let (ops_tx, mut ops_rx) = mpsc::channel::<(String, u64, Vec<u8>)>(4);
        register_ops_handler(&b.home, Arc::new(move |lnk, sid, data| {
            let _ = ops_tx.try_send((lnk.to_string(), sid, data));
        }));
        let ops_payload = b"{\"ops\":[1,2,3]}".repeat(40);
        assert!(send_ops(&a.home, &link_id, 99, &ops_payload));
        let (got_link, got_sid, got_ops) = tokio::time::timeout(Duration::from_secs(2), ops_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((got_link.as_str(), got_sid, got_ops), (link_id.as_str(), 99, ops_payload));

        // 5b. Typed OpSyncMsg::Have over TAG_OPS via opsync::send + opsync::register_handler.
        let (sync_tx, mut sync_rx) = mpsc::channel::<(String, u64, opsync::OpSyncMsg)>(4);
        opsync::register_handler(&b.home, Arc::new(move |lnk, sid, msg| {
            let _ = sync_tx.try_send((lnk.to_string(), sid, msg));
        }));
        let mut vv = std::collections::BTreeMap::new();
        vv.insert("m1".to_string(), 3);
        let have_msg = opsync::OpSyncMsg::Have { uid: "bot-alpha".into(), vv };
        assert!(opsync::send(&a.home, &link_id, opsync::STREAM_BOT_OPS, &have_msg));
        let (sl, ssid, smsg) = tokio::time::timeout(Duration::from_secs(2), sync_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((sl.as_str(), ssid, smsg), (link_id.as_str(), opsync::STREAM_BOT_OPS, have_msg));

        let (exec_tx, mut exec_rx) = mpsc::channel::<(String, u64, u8, u64, Vec<u8>)>(4);
        register_exec_handler(&b.home, Arc::new(move |lnk, eid, ch, seq, data| {
            let _ = exec_tx.try_send((lnk.to_string(), eid, ch, seq, data));
        }));
        assert!(send_exec_stream(&a.home, &link_id, 7, EXEC_STDOUT, 1, b"build ok\n"));
        let (el, eid, ch, seq, edata) = tokio::time::timeout(Duration::from_secs(2), exec_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((el.as_str(), eid, ch, seq, edata), (link_id.as_str(), 7, EXEC_STDOUT, 1, b"build ok\n".to_vec()));

        super::super::quiet::exercise(&a.hub,&b.hub,&link_id).await;
        // 6. Planned restart `peer_draining` notice arrives over /far/ws and marks B as draining on A.
        assert!(!is_draining(&a.home, &link_id));
        let sent = announce_draining(&b.home, "build", "20261205-abcdef1234", 12345, 25_000);
        assert_eq!(sent, 1);
        for _ in 0..50 {
            if is_draining(&a.home, &link_id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(is_draining(&a.home, &link_id), "A recorded B as draining");
        let (reason, build, rem_ms) = drain_info(&a.home, &link_id).unwrap();
        assert_eq!(reason, "build");
        assert_eq!(build, "20261205-abcdef1234");
        assert!(rem_ms > 0 && rem_ms <= 25_000);

        conn.abort();
        srv.abort();
    }

    #[test]
    fn v2_binary_frames_and_https_url_helpers_round_trip() {
        assert!(is_dialable_url("http://100.64.0.1:3799"));
        assert!(is_dialable_url("https://cloud.example.ts.net"));
        assert!(!is_dialable_url("ws://100.64.0.1:3799"));
        assert!(!is_dialable_url(""));
        assert_eq!(ws_url_for("http://127.0.0.1:3799/"), Some(("ws://127.0.0.1:3799/far/ws".into(), false)));
        assert_eq!(ws_url_for("https://cloud.example.ts.net/"), Some(("wss://cloud.example.ts.net/far/ws".into(), true)));
        assert_eq!(ws_url_for("ftp://x"), None);

        // Verify rustls ClientConfig builds cleanly with ring + webpki + native roots.
        let _cfg = default_tls_config();

        // TAG_BLOB round-trip
        let sha = [0xab; 32];
        let enc = encode_blob(12, sha, 4096, 8192, b"raw-bytes");
        assert_eq!(enc[0], TAG_BLOB);
        match decode_frame(&enc).unwrap() {
            Frame::Blob { req_id, sha256, offset, total, data } => {
                assert_eq!((req_id, sha256, offset, total, data), (12, sha, 4096, 8192, b"raw-bytes".to_vec()));
            }
            other => panic!("expected blob, got {other:?}"),
        }
        assert!(decode_frame(&[TAG_BLOB, 1, 2, 3]).is_none(), "truncated blob rejected");

        // TAG_OPS raw + compressed round-trip
        let small_ops = b"small";
        let enc_s = encode_ops(5, small_ops);
        assert_eq!((enc_s[0], enc_s[9]), (TAG_OPS, OPS_FLAG_RAW));
        match decode_frame(&enc_s).unwrap() {
            Frame::Ops { stream_id, payload } => assert_eq!((stream_id, payload), (5, small_ops.to_vec())),
            other => panic!("expected ops, got {other:?}"),
        }
        let big_ops = b"repeated-op-payload ".repeat(64);
        let enc_b = encode_ops(6, &big_ops);
        assert_eq!((enc_b[0], enc_b[9]), (TAG_OPS, OPS_FLAG_DEFLATE));
        assert!(enc_b.len() < big_ops.len() / 4);
        match decode_frame(&enc_b).unwrap() {
            Frame::Ops { stream_id, payload } => assert_eq!((stream_id, payload), (6, big_ops)),
            other => panic!("expected compressed ops, got {other:?}"),
        }

        // TAG_EXEC_STREAM round-trip
        let enc_e = encode_exec_stream(44, EXEC_STDERR, 9, b"err line");
        assert_eq!(enc_e[0], TAG_EXEC_STREAM);
        match decode_frame(&enc_e).unwrap() {
            Frame::ExecStream { exec_id, channel, seq, payload } => {
                assert_eq!((exec_id, channel, seq, payload), (44, EXEC_STDERR, 9, b"err line".to_vec()));
            }
            other => panic!("expected exec stream, got {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn https_peer_initiates_rustls_tls_client_hello_instead_of_skipping() {
        use crate::net::{
            farstore::FarStore,
            peering::tests::{know, link_by_code, node_extra},
        };
        use tokio::io::AsyncReadExt;

        let a = node_extra("peerws-tls-a", false, false, None).await;
        let b = node_extra("peerws-tls-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link_id = link_by_code(&b, &a).await;
        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = oneshot::channel::<u8>();
        let srv = tokio::spawn(async move {
            if let Ok((mut s, _)) = listener.accept().await {
                let mut first = [0u8; 1];
                if s.read_exact(&mut first).await.is_ok() {
                    let _ = tx.send(first[0]);
                }
            }
        });

        let url = format!("https://127.0.0.1:{port}");
        let _ = connect_outbound(a.hub.clone(), sa, link_id, url).await;
        let first_byte = tokio::time::timeout(Duration::from_secs(3), rx)
            .await
            .expect("https:// peer was dialed instead of skipped")
            .expect("server read first byte");
        assert_eq!(first_byte, 0x16, "expected TLS ClientHello record (0x16) on https:// peer");
        srv.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn draining_peer_is_not_marked_away_until_grace_window_expires() {
        use crate::net::{farstore::FarStore, peering::tests::node_extra};

        let a = node_extra("peerws-drain-a", false, false, None).await;
        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        a.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sa.clone(), false)));
        // Register a peer pointing at a closed loopback port (not in the in-memory mock) so
        // rpc::post & mirror::ask_origins fail with unavailable/away.
        let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = closed_listener.local_addr().unwrap().port();
        drop(closed_listener);
        let link_id = "peer-drain-dead".to_string();
        sa.peering.table.from_lines(
            &[
                json!({"$":"PeerSet","id":link_id,"name":"dead-b","url":format!("http://127.0.0.1:{closed_port}"),"at":1}).to_string(),
                json!({"$":"SettingSet","key":format!("peer.own.{link_id}"),"value":"pair","at":1}).to_string(),
            ],
            1,
        );
        a.hub.mirrors().set_away(&link_id, false);

        // While draining grace window is active, neither rpc::post nor mirror::ask_origins flips the peer to away.
        set_draining_for_test(&a.home, &link_id, "build", "20261205-abc1234", Duration::from_millis(250));
        let (code, _) = crate::net::rpc::post(&sa, &a.hub, &link_id, &json!({"id":0,"m":"home.state","p":{}}).to_string()).await;
        assert!(crate::net::rpc::unavailable(code));
        assert!(
            a.hub.mirrors().away_since(&link_id).is_none(),
            "rpc::post must not mark a draining peer away during its grace window"
        );
        crate::mirror::ask_origins(&a.hub, &link_id).await;
        assert!(
            a.hub.mirrors().away_since(&link_id).is_none(),
            "mirror::ask_origins must not mark a draining peer away during its grace window"
        );

        // Once the grace window expires, the peer is no longer draining and flips to away on failed RPC.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!is_draining(&a.home, &link_id));
        let (code2, _) = crate::net::rpc::post(&sa, &a.hub, &link_id, &json!({"id":0,"m":"home.state","p":{}}).to_string()).await;
        assert!(crate::net::rpc::unavailable(code2));
        assert!(
            a.hub.mirrors().away_since(&link_id).is_some(),
            "expired draining peer must flip to away when still unreachable"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn same_second_reconnect_is_not_rejected_as_replay() {
        use crate::net::{
            farstore::FarStore,
            peering::tests::{know, link_by_code, node_extra},
        };

        let a = node_extra("peerws-replay-a", false, false, None).await;
        let b = node_extra("peerws-replay-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link_id = link_by_code(&b, &a).await;

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        start(&a.hub, sa.clone());
        start(&b.hub, sb.clone());

        let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url_b = format!("http://127.0.0.1:{}", lb.local_addr().unwrap().port());
        let hb_srv = b.hub.clone();
        let srv_b = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = lb.accept().await else { break };
                let h = hb_srv.clone();
                tokio::spawn(async move {
                    let _ = crate::wire::serve(h, s).await;
                });
            }
        });

        // Connect, disconnect immediately (same wall-clock second), and reconnect twice in rapid succession.
        for attempt in 0..3 {
            let conn = tokio::spawn(connect_outbound(
                a.hub.clone(),
                sa.clone(),
                link_id.clone(),
                url_b.clone(),
            ));
            for _ in 0..60 {
                if connected(&a.home, &link_id) && connected(&b.home, &link_id) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
            assert!(
                connected(&a.home, &link_id) && connected(&b.home, &link_id),
                "attempt {attempt}: rapid /far/ws reconnect must not be rejected as replay"
            );
            disconnect(&a.home, &link_id);
            disconnect(&b.home, &link_id);
            conn.abort();
            disconnect_for_test(&a.home, &link_id);
            disconnect_for_test(&b.home, &link_id);
        }
        srv_b.abort();
    }
}
