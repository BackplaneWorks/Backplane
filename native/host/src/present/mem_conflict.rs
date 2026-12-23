//! Pure memory-conflict picker projection (`conflict_cards_of`), resolve-op builder (`build_resolve_op`),
//! and live hub gatherer/applier (`conflict_cards_now`, `apply_resolve_op`).
//!
//! Built directly on `State::memory_conflicts(uid)` (disjoint `memx:<origin>:<key>` storage from M3):
//! clients render `"Edited on Desktop and on Laptop: keep which?"` from structured `{key, versions[]}`
//! and never see raw internal conflict keys.
use super::{arg_str, FleetArg};
use crate::hub::Hub;
use crate::state::State;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// Complete exported list of memory-conflict picker catalog keys (dot-spelled, zero underscores).
pub const ALL_MEM_CONFLICT_LABEL_KEYS: &[&str] = &[
    "memory.conflict.prompt",
    "memory.conflict.prompt.many",
    "memory.conflict.keep",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConflictMachineRef {
    pub mid: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConflictVersionCard {
    pub rn: String,
    pub machine: ConflictMachineRef,
    pub at: u64,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConflictKeepAction {
    pub id: String,
    pub rn: String,
    pub label_key: String,
    pub args: Vec<FleetArg>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MemoryConflictCard {
    pub key: String,
    pub label_key: String,
    pub args: Vec<FleetArg>,
    pub versions: Vec<ConflictVersionCard>,
    pub allowed_actions: Vec<ConflictKeepAction>,
    pub revision: String,
}

/// Build structured conflict-picker cards for every conflicted memory key on `uid`.
pub fn conflict_cards_of(
    st: &State,
    uid: &str,
    name_of: impl Fn(&str) -> String,
) -> Vec<MemoryConflictCard> {
    st.memory_conflicts(uid)
        .into_iter()
        .map(|c| {
            let versions: Vec<ConflictVersionCard> = c
                .versions
                .into_iter()
                .map(|v| {
                    let mname = name_of(&v.origin);
                    ConflictVersionCard {
                        rn: v.rn,
                        machine: ConflictMachineRef {
                            mid: v.origin,
                            name: mname,
                        },
                        at: v.at,
                        value: v.value,
                    }
                })
                .collect();

            let (label_key, args) = if versions.len() == 2 {
                (
                    "memory.conflict.prompt",
                    vec![
                        arg_str("key", &c.key),
                        arg_str("first", &versions[0].machine.name),
                        arg_str("second", &versions[1].machine.name),
                    ],
                )
            } else {
                (
                    "memory.conflict.prompt.many",
                    vec![
                        arg_str("key", &c.key),
                        arg_str("count", versions.len().to_string()),
                    ],
                )
            };

            let allowed_actions: Vec<ConflictKeepAction> = versions
                .iter()
                .map(|v| ConflictKeepAction {
                    id: "keep_version".to_string(),
                    rn: v.rn.clone(),
                    label_key: "memory.conflict.keep".to_string(),
                    args: vec![arg_str("machine", &v.machine.name)],
                })
                .collect();

            let rev_src = json!({
                "key": c.key,
                "versions": versions,
            })
            .to_string();
            let revision = hex::encode(&Sha256::digest(rev_src.as_bytes())[..8]);

            MemoryConflictCard {
                key: c.key,
                label_key: label_key.to_string(),
                args,
                versions,
                allowed_actions,
                revision,
            }
        })
        .collect()
}

/// Construct the winning `UberOp` JSON event that resolves a memory conflict by keeping `chosen_value`.
#[allow(clippy::too_many_arguments)]
pub fn build_resolve_op(
    uid: &str,
    key: &str,
    chosen_value: Value,
    ctx_rn: &str,
    origin: &str,
    n: u64,
    stamp: &str,
    at: u64,
) -> Value {
    let op_body = json!({
        "k": "mem",
        "key": key,
        "value": chosen_value,
        "ctx": ctx_rn,
        "resolve": true,
    })
    .to_string();
    json!({
        "$": "UberOp",
        "uid": uid,
        "origin": origin,
        "n": n,
        "stamp": stamp,
        "op": op_body,
        "at": at,
    })
}

/// Incremental fallback fold of only `UberOp` / `UberSet` events when `Bots` is not
/// attached to the hub (e.g. standalone unit-test hubs). Each log line is scanned at
/// most once, pre-filtered before JSON parsing, and bounded to 32 stores.
struct UberFallbackCache {
    seen: usize,
    st: State,
}

static UBER_FALLBACK: std::sync::LazyLock<
    std::sync::Mutex<Vec<(std::path::PathBuf, UberFallbackCache)>>,
> = std::sync::LazyLock::new(Default::default);

async fn with_uber_state<R>(hub: &Arc<Hub>, f: impl FnOnce(&State) -> R) -> R {
    if let Some(bots) = crate::bots::api::of(hub) {
        let world = bots.world_read().await;
        return f(&world.ub);
    }
    let path = hub.store.path().to_path_buf();
    let len = hub.store.len();
    let mut cache = UBER_FALLBACK.lock().unwrap_or_else(|e| e.into_inner());
    let idx = if let Some(i) = cache.iter().position(|(p, _)| *p == path) {
        i
    } else {
        if cache.len() >= 32 {
            cache.remove(0);
        }
        cache.push((path, UberFallbackCache { seen: 0, st: State::new() }));
        cache.len() - 1
    };
    let entry = &mut cache[idx].1;
    if entry.seen > len {
        *entry = UberFallbackCache { seen: 0, st: State::new() };
    }
    while entry.seen < len {
        let to = (entry.seen + 4096).min(len);
        if let Ok(lines) = hub.store.range(entry.seen, to) {
            for line in lines {
                if line.contains("\"UberOp\"") || line.contains("\"UberSet\"") {
                    entry.st.apply_line(&line);
                }
            }
        }
        entry.seen = to;
    }
    f(&entry.st)
}

#[cfg(test)]
fn fold_hub_state(hub: &Hub) -> State {
    let mut st = State::new();
    let len = hub.store.len();
    for at in (0..len).step_by(2000) {
        if let Ok(lines) = hub.store.range(at, (at + 2000).min(len)) {
            for line in lines {
                if line.contains("\"UberOp\"") || line.contains("\"UberSet\"") {
                    st.apply_line(&line);
                }
            }
        }
    }
    st
}

/// Gather live memory-conflict cards for `uid` from `hub`'s incremental `UberOp` fold + machine names.
pub(crate) fn conflict_cards_from_state(
    hub: &Arc<Hub>,
    st: &State,
    uid: &str,
    here_name: &str,
) -> Vec<MemoryConflictCard> {
    let names = hub.mirrors().names();
    conflict_cards_of(st, uid, |mid| {
        if mid == "local" {
            return here_name.to_string();
        }
        names
            .iter()
            .find(|(l, _)| l == mid)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| mid.to_string())
    })
}

pub async fn conflict_cards_now(hub: &Arc<Hub>, uid: &str) -> Vec<MemoryConflictCard> {
    let here_name = crate::net::botnet::name().await;
    with_uber_state(hub, |st| conflict_cards_from_state(hub, st, uid, &here_name)).await
}

/// Commit a conflict-resolution `UberOp` (`resolve: true`) directly to `hub`'s event store,
/// advancing `origin`'s sequence number and HLC stamp above the current `uber.hlc.<uid>`.
pub async fn apply_resolve_op(
    hub: &Arc<Hub>,
    uid: &str,
    key: &str,
    chosen_value: Value,
    ctx_rn: &str,
    origin: &str,
) -> Result<Value, String> {
    if uid.is_empty() || key.is_empty() || origin.is_empty() {
        return Err("uid, key, and origin are required".into());
    }
    let (next_n, prev_ts) = with_uber_state(hub, |st| {
        let next_n = st.bot_vv(uid).get(origin).copied().unwrap_or(0).saturating_add(1);
        let prev_hlc = st
            .settings
            .get(&format!("uber.hlc.{uid}"))
            .map(String::as_str)
            .unwrap_or("");
        let prev_ts: u64 = prev_hlc
            .split('.')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        (next_n, prev_ts)
    })
    .await;
    let now_s = crate::hub::now_ms() / 1000;
    let stamp_ts = now_s.max(prev_ts.saturating_add(1));
    let stamp = format!("{stamp_ts:010}.000000.{origin}");
    let ev = build_resolve_op(uid, key, chosen_value, ctx_rn, origin, next_n, &stamp, now_s);
    hub.commit(&ev).await.map_err(|e| format!("commit resolve op: {e}"))?;
    Ok(ev)
}

/// Hub RPC handler for live memory-conflict inspection and resolution:
/// - `bot.memory.conflicts {uid}` (read-only) -> `{uid, conflicts: [MemoryConflictCard]}`
/// - `bot.memory.resolve {uid, key, keep?, value?, ctx_rn?, origin?}` (mutating) ->
///   commits `UberOp` (`resolve: true`) via `apply_resolve_op` and returns remaining conflicts.
pub struct Rpc;
impl crate::api::RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] {
        &["bot.memory.conflicts", "bot.memory.resolve"]
    }

    fn call<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        _who: &'a crate::api::Caller,
        id: &'a Value,
        method: &'a str,
        p: &'a Value,
    ) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            match method {
                "bot.memory.conflicts" => {
                    let uid = p["uid"].as_str().unwrap_or("");
                    if uid.is_empty() {
                        return vec![json!({"t":"reply","id":id,"ok":false,"error":"uid is required"})];
                    }
                    let conflicts = conflict_cards_now(hub, uid).await;
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"uid":uid,"conflicts":conflicts}})]
                }
                "bot.memory.resolve" => {
                    let uid = p["uid"].as_str().unwrap_or("");
                    let key = p["key"].as_str().unwrap_or("");
                    let origin = p["origin"].as_str().filter(|s| !s.is_empty()).unwrap_or("local");
                    if uid.is_empty() || key.is_empty() {
                        return vec![json!({"t":"reply","id":id,"ok":false,"error":"uid and key are required"})];
                    }
                    let (chosen_value, ctx_rn) = if let Some(keep_rn) = p["keep"].as_str().filter(|s| !s.is_empty()) {
                        let cards = conflict_cards_now(hub, uid).await;
                        let Some(ver) = cards
                            .into_iter()
                            .find(|c| c.key == key)
                            .and_then(|c| c.versions.into_iter().find(|v| v.rn == keep_rn))
                        else {
                            return vec![json!({"t":"reply","id":id,"ok":false,"error":"conflict version not found"})];
                        };
                        (ver.value, ver.rn)
                    } else if !p["value"].is_null() {
                        let ctx = p["ctx_rn"].as_str().unwrap_or("").to_string();
                        (p["value"].clone(), ctx)
                    } else {
                        return vec![json!({"t":"reply","id":id,"ok":false,"error":"keep or value is required"})];
                    };
                    match apply_resolve_op(hub, uid, key, chosen_value, &ctx_rn, origin).await {
                        Ok(ev) => {
                            let conflicts = conflict_cards_now(hub, uid).await;
                            vec![json!({"t":"reply","id":id,"ok":true,"result":{"uid":uid,"key":key,"event":ev,"conflicts":conflicts}})]
                        }
                        Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
                    }
                }
                _ => vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})],
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn live_hub_conflict_cards_now_and_apply_resolve_op_clears_conflict() {
        let home = crate::plat::tmp::dir("mem-conflict-live");
        let hub = Hub::start(
            crate::hub::Cfg {
                home: home.to_path_buf(),
                version: "0.18.0".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        )
        .await
        .unwrap();

        hub.commit(&json!({"$":"UberOp","uid":"bot-live","origin":"m1","n":1,"stamp":"0000000001.000000.m1","op":r#"{"k":"mem","key":"bom","value":"v1"}"#,"at":10})).await.unwrap();
        hub.commit(&json!({"$":"UberOp","uid":"bot-live","origin":"m1","n":2,"stamp":"0000000005.000000.m1","op":r#"{"k":"mem","key":"bom","value":"v2-desktop","ctx":"m1.1"}"#,"at":20})).await.unwrap();
        hub.commit(&json!({"$":"UberOp","uid":"bot-live","origin":"m2","n":1,"stamp":"0000000003.000000.m2","op":r#"{"k":"mem","key":"bom","value":"v2-laptop","ctx":"m1.1"}"#,"at":25})).await.unwrap();

        let cards = conflict_cards_now(&hub, "bot-live").await;
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].key, "bom");

        let chosen = &cards[0].versions[1];
        apply_resolve_op(&hub, "bot-live", "bom", chosen.value.clone(), &chosen.rn, "m1")
            .await
            .unwrap();
        assert!(conflict_cards_now(&hub, "bot-live").await.is_empty());
        let st = fold_hub_state(&hub);
        assert!(st.settings["uber.r.bot-live.mem:bom"].contains("v2-laptop"));
    }

}
