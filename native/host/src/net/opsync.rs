//! Collapsed op-sync protocol (`have` / `ops` / `snap`) over `/far/ws` `TAG_OPS (0x05)`.
//!
//! Consolidates multi-bot op-log replication (`state::uber`), shared settings ops, and intent
//! acknowledgements onto 3 well-typed stream IDs over the persistent `/far/ws` binary socket,
//! eliminating per-feature polling loops and keeping idle bandwidth at zero.
use crate::state::State;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Stream IDs carried in `/far/ws` v2 `TAG_OPS` frames.
pub const STREAM_BOT_OPS: u64 = 1;
pub const STREAM_SETTINGS_OPS: u64 = 2;
pub const STREAM_INTENT_OPS: u64 = 3;

/// Maximum ops per `Ops` batch frame (keeps frames compact and bounded under `MAX_DECODED`).
pub const MAX_OPS_BATCH: usize = 256;

/// Wire message carried inside a `TAG_OPS` binary frame (auto-DEFLATE compressed by `peerws::encode_ops`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum OpSyncMsg {
    /// Advertise the sender's version vector for `uid` (`origin -> max_n`).
    Have {
        uid: String,
        vv: BTreeMap<String, u64>,
    },
    /// Deliver causal ops for `uid` newer than the peer's `Have` vector.
    Ops {
        uid: String,
        ops: Vec<Value>,
        #[serde(default)]
        more: bool,
    },
    /// Compact snapshot of current registers for `uid` when a peer is far behind or fresh.
    Snap {
        uid: String,
        vv: BTreeMap<String, u64>,
        registers: BTreeMap<String, Value>,
    },
    /// Intent delivery / acknowledgement (with optional `moved` re-addressing).
    Intent {
        uid: String,
        intent_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        moved_to: Option<String>,
        #[serde(default)]
        ack: bool,
    },
}

/// Encode an `OpSyncMsg` to compact JSON bytes for `peerws::send_ops(home, link, stream_id, &bytes)`.
pub fn encode_msg(msg: &OpSyncMsg) -> Result<Vec<u8>, String> {
    serde_json::to_vec(msg).map_err(|e| format!("encode opsync: {e}"))
}

/// Decode an `OpSyncMsg` from a `TAG_OPS` payload.
pub fn decode_msg(bytes: &[u8]) -> Result<OpSyncMsg, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("decode opsync: {e}"))
}

/// Compute the bounded delta `OpSyncMsg::Ops` for `uid` given a peer's `Have` version vector.
pub fn build_delta(st: &State, uid: &str, peer_have: &BTreeMap<String, u64>, limit: usize) -> OpSyncMsg {
    let cap = limit.clamp(1, MAX_OPS_BATCH);
    let mut ops = st.bot_ops_since(uid, peer_have, cap + 1);
    let more = ops.len() > cap;
    if more {
        ops.truncate(cap);
    }
    OpSyncMsg::Ops {
        uid: uid.to_string(),
        ops,
        more,
    }
}

/// Build a `Have` message for every bot `uid` present in `st`.
pub fn build_all_haves(st: &State) -> Vec<OpSyncMsg> {
    st.bot_uids()
        .into_iter()
        .map(|uid| {
            let vv = st.bot_vv(&uid);
            OpSyncMsg::Have { uid, vv }
        })
        .collect()
}

/// Send an `OpSyncMsg` over `/far/ws` `TAG_OPS` if the peer supports v2 binary frames.
pub fn send(home: &std::path::Path, link: &str, stream_id: u64, msg: &OpSyncMsg) -> bool {
    if !super::supports_v2(home, link) {
        return false;
    }
    let Ok(bytes) = encode_msg(msg) else {
        return false;
    };
    super::send_ops(home, link, stream_id, &bytes)
}

/// Register a typed `OpSyncMsg` handler on `/far/ws` `TAG_OPS` for `home`.
pub fn register_handler(
    home: &std::path::Path,
    handler: std::sync::Arc<dyn Fn(&str, u64, OpSyncMsg) + Send + Sync>,
) {
    super::register_ops_handler(
        home,
        std::sync::Arc::new(move |link, stream_id, payload| {
            if let Ok(msg) = decode_msg(&payload) {
                handler(link, stream_id, msg);
            }
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn opsync_round_trips_have_ops_snap_and_computes_bounded_multi_bot_delta() {
        let mut st = State::new();
        for n in 1..=5u64 {
            let line = serde_json::to_string(&json!({
                "$": "UberOp",
                "uid": "bot-alpha",
                "origin": "m1",
                "n": n,
                "stamp": format!("{n:010}.000000.m1"),
                "op": json!({"k": "mem", "key": format!("k{n}"), "value": n}).to_string(),
                "at": n * 10,
            }))
            .unwrap();
            st.apply_line(&line);
        }
        let line_b = serde_json::to_string(&json!({
            "$": "UberOp",
            "uid": "bot-beta",
            "origin": "m2",
            "n": 1,
            "stamp": "0000000001.000000.m2",
            "op": json!({"k": "space", "spec": "beta"}).to_string(),
            "at": 50,
        }))
        .unwrap();
        st.apply_line(&line_b);

        let haves = build_all_haves(&st);
        assert_eq!(haves.len(), 2);

        let mut peer_have = BTreeMap::new();
        peer_have.insert("m1".to_string(), 2);
        let delta = build_delta(&st, "bot-alpha", &peer_have, 2);
        let enc = encode_msg(&delta).unwrap();
        let dec = decode_msg(&enc).unwrap();
        assert_eq!(dec, delta);
        match dec {
            OpSyncMsg::Ops { uid, ops, more } => {
                assert_eq!(uid, "bot-alpha");
                assert_eq!(ops.len(), 2);
                assert!(more, "3 ops remaining with limit=2 must set more=true");
                assert_eq!(ops[0]["n"], 3);
                assert_eq!(ops[1]["n"], 4);
            }
            other => panic!("expected Ops, got {other:?}"),
        }

        let intent = OpSyncMsg::Intent {
            uid: "bot-alpha".into(),
            intent_id: "i-1".into(),
            moved_to: Some("m2".into()),
            ack: true,
        };
        assert_eq!(decode_msg(&encode_msg(&intent).unwrap()).unwrap(), intent);
    }
}
