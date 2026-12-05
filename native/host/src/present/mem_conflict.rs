//! Pure memory-conflict picker projection (`conflict_cards_of`) + resolve-op builder (`build_resolve_op`).
//!
//! Built directly on `State::memory_conflicts(uid)` (disjoint `memx:<origin>:<key>` storage from M3):
//! clients render `"Edited on Desktop and on Laptop: keep which?"` from structured `{key, versions[]}`
//! and never see raw internal conflict keys.
use super::{arg_str, FleetArg};
use crate::state::State;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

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
}
