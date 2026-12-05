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

fn fold_hub_state(hub: &Hub) -> State {
    let mut st = State::new();
    let len = hub.store.len();
    for at in (0..len).step_by(2000) {
        if let Ok(lines) = hub.store.range(at, (at + 2000).min(len)) {
            for line in lines {
                st.apply_line(&line);
            }
        }
    }
    st
}

/// Gather live memory-conflict cards for `uid` from `hub`'s folded state + machine names.
pub async fn conflict_cards_now(hub: &Arc<Hub>, uid: &str) -> Vec<MemoryConflictCard> {
    let st = fold_hub_state(hub);
    let names = hub.mirrors().names();
    let here_name = crate::plat::hub::hostname();
    conflict_cards_of(&st, uid, |mid| {
        if mid == "local" {
            return here_name.clone();
        }
        names
            .iter()
            .find(|(l, _)| l == mid)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| mid.to_string())
    })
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
    let st = fold_hub_state(hub);
    let next_n = st.bot_vv(uid).get(origin).copied().unwrap_or(0).saturating_add(1);
    let now_s = crate::hub::now_ms() / 1000;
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
    let stamp_ts = now_s.max(prev_ts.saturating_add(1));
    let stamp = format!("{stamp_ts:010}.000000.{origin}");
    let ev = build_resolve_op(uid, key, chosen_value, ctx_rn, origin, next_n, &stamp, now_s);
    hub.commit(&ev).await.map_err(|e| format!("commit resolve op: {e}"))?;
    Ok(ev)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_picker_projects_concurrent_edits_and_resolve_op_clears_card() {
        let mut st = State::new();
        let ev = |o: &str, n: u64, stamp: &str, op: &str, at: u64| {
            serde_json::to_string(&json!({"$":"UberOp","uid":"bot-1","origin":o,"n":n,"stamp":stamp,"op":op,"at":at})).unwrap()
        };
        st.apply_line(&ev("m1", 1, "0000000001.000000.m1", r#"{"k":"mem","key":"pcb","value":"rev A"}"#, 100));
        st.apply_line(&ev("m1", 2, "0000000005.000000.m1", r#"{"k":"mem","key":"pcb","value":"rev B desktop","ctx":"m1.1"}"#, 200));
        st.apply_line(&ev("m2", 1, "0000000003.000000.m2", r#"{"k":"mem","key":"pcb","value":"rev B laptop","ctx":"m1.1"}"#, 205));

        let name_of = |mid: &str| match mid {
            "m1" => "Desktop".to_string(),
            "m2" => "Laptop".to_string(),
            other => other.to_string(),
        };

        let cards = conflict_cards_of(&st, "bot-1", name_of);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].key, "pcb");
        assert_eq!(cards[0].label_key, "memory.conflict.prompt");
        assert_eq!(cards[0].args[1].v, "Desktop");
        assert_eq!(cards[0].args[2].v, "Laptop");
        assert_eq!(cards[0].allowed_actions.len(), 2);

        // User chooses Laptop's version -> build_resolve_op clears the conflict cleanly!
        let chosen = &cards[0].versions[1];
        assert_eq!(chosen.machine.name, "Laptop");
        let resolve_ev = build_resolve_op(
            "bot-1",
            &cards[0].key,
            chosen.value.clone(),
            &chosen.rn,
            "m1",
            3,
            "0000000009.000000.m1",
            300,
        );
        st.apply_line(&resolve_ev.to_string());

        assert!(conflict_cards_of(&st, "bot-1", name_of).is_empty(), "conflict card must disappear after resolution");
        assert!(st.settings["uber.r.bot-1.mem:pcb"].contains("rev B laptop"));

        for k in ALL_MEM_CONFLICT_LABEL_KEYS {
            assert!(!k.contains('_'), "catalog key must not contain underscore: {k}");
        }
    }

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
