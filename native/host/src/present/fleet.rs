//! Pure one-line fleet version bar projection (`fleet_of`).
//!
//! Emits structured `{label_key, args, tone, machines[], revision}` with dot-spelled catalog keys
//! (zero hub-written sentences). Returns `None` when there is only one machine (a fleet bar for
//! one computer is noise; during its own update the presence line says `home.restarting`).
use crate::update::log_level::{DowngradeRefusal, ProbationBlocked, RaiseBlocked};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Canonical dot-spelled catalog key conversion (`_` -> `.`).
pub fn catalog_key(code: &str) -> String {
    code.replace('_', ".")
}

/// Complete exported list of fleet bar label keys for `en`/`es`/`ja` catalog parity tests.
pub const ALL_FLEET_LABEL_KEYS: &[&str] = &[
    "fleet.current",
    "fleet.rolling",
    "fleet.draining",
    "fleet.away.behind",
    "fleet.probation",
    "fleet.soak",
    "fleet.standby.lagging",
    "fleet.refused.log.too.new",
    "fleet.refused.log.too.new.generic",
    "fleet.machine.current",
    "fleet.machine.older",
    "fleet.machine.draining",
    "fleet.machine.away",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FleetMachineFact {
    pub mid: String,
    pub name: String,
    pub version: String,
    pub older: bool,
    pub away: bool,
    /// Active planned-restart drain info `(reason, build, remaining_ms)` from `peerws::drain_info`.
    pub draining: Option<(String, String, u64)>,
}

#[derive(Clone, Debug, Default)]
pub struct FleetFacts {
    pub local_version: String,
    pub machines: Vec<FleetMachineFact>,
    pub probation: Option<ProbationBlocked>,
    pub downgrade: Option<DowngradeRefusal>,
    pub raise_blocked: Option<RaiseBlocked>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FleetMachineRow {
    pub mid: String,
    pub name: String,
    pub version: String,
    /// `"current"` | `"older"` | `"draining"` | `"away"`
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    pub label_key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FleetView {
    pub label_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    pub args: Value,
    /// `"neutral"` | `"attention"`
    pub tone: String,
    pub machines: Vec<FleetMachineRow>,
    pub revision: String,
}

fn hash_revision(label_key: &str, tone: &str, args: &Value, machines: &[FleetMachineRow]) -> String {
    let payload = json!({
        "label_key": label_key,
        "tone": tone,
        "args": args,
        "machines": machines,
    })
    .to_string();
    let digest = Sha256::digest(payload.as_bytes());
    hex::encode(&digest[..8])
}

/// Pure fleet version bar projection.
///
/// - Returns `None` for single-machine setups (`machines.len() <= 1`) unless a downgrade refusal
///   or active probation requires surfacing.
/// - Draining/restarting machines always show `"draining"` ("back shortly"), never `"away"`.
/// - Away machines holding the fleet back use `"neutral"` tone (not an error tone).
pub fn fleet_of(facts: &FleetFacts) -> Option<FleetView> {
    let mut sorted = facts.machines.clone();
    sorted.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.mid.cmp(&b.mid)));

    let machines: Vec<FleetMachineRow> = sorted
        .iter()
        .map(|m| {
            let (state, reason_code, label_key) = if m.draining.is_some() {
                ("draining", Some("home.restarting".to_string()), "fleet.machine.draining")
            } else if m.away {
                ("away", None, "fleet.machine.away")
            } else if m.older {
                ("older", None, "fleet.machine.older")
            } else {
                ("current", None, "fleet.machine.current")
            };
            FleetMachineRow {
                mid: m.mid.clone(),
                name: m.name.clone(),
                version: m.version.clone(),
                state: state.to_string(),
                reason_code,
                label_key: label_key.to_string(),
            }
        })
        .collect();

    let total = sorted.len();
    let current = sorted.iter().filter(|m| !m.older && !m.away && m.draining.is_none()).count();

    let (label_key, reason_code, args, tone) = if let Some(ref d) = facts.downgrade {
        let key = if d.min_version.is_some() {
            "fleet.refused.log.too.new"
        } else {
            "fleet.refused.log.too.new.generic"
        };
        (
            key.to_string(),
            Some(d.reason_code.clone()),
            json!({
                "this_version": d.this_version,
                "min_version": d.min_version,
            }),
            "attention".to_string(),
        )
    } else if let Some(ref p) = facts.probation {
        (
            "fleet.probation".to_string(),
            Some(p.reason_code.clone()),
            json!({"until_ms": {"v": p.until_ms, "as": "time"}}),
            "neutral".to_string(),
        )
    } else if total <= 1 {
        // One machine only: draw nothing (a fleet bar for one computer is noise).
        return None;
    } else if let Some(draining) = sorted.iter().find(|m| m.draining.is_some()) {
        (
            "fleet.draining".to_string(),
            Some("home.restarting".to_string()),
            json!({
                "machine": draining.name,
                "mid": draining.mid,
                "current": current,
                "total": total,
                "version": facts.local_version,
            }),
            "neutral".to_string(),
        )
    } else if let Some(next_online) = sorted.iter().find(|m| m.older && !m.away) {
        (
            "fleet.rolling".to_string(),
            None,
            json!({
                "current": current,
                "total": total,
                "version": facts.local_version,
                "next": next_online.name,
                "next_mid": next_online.mid,
            }),
            "neutral".to_string(),
        )
    } else if let Some(away_behind) = sorted.iter().find(|m| m.away && m.older) {
        (
            "fleet.away.behind".to_string(),
            None,
            json!({
                "machine": away_behind.name,
                "mid": away_behind.mid,
                "version": away_behind.version,
                "current": current,
                "total": total,
            }),
            "neutral".to_string(),
        )
    } else if let Some(ref rb) = facts.raise_blocked {
        match rb.reason_code.as_str() {
            "update.raise.standbys_not_ready" => {
                let first = rb.lagging_standbys.first();
                (
                    "fleet.standby.lagging".to_string(),
                    Some(rb.reason_code.clone()),
                    json!({
                        "machine": first.map(|s| s.name.as_str()).unwrap_or(""),
                        "mid": first.map(|s| s.mid.as_str()).unwrap_or(""),
                        "count": rb.lagging_standbys.len(),
                        "standbys": rb.lagging_standbys,
                    }),
                    "neutral".to_string(),
                )
            }
            _ => (
                "fleet.soak".to_string(),
                Some(rb.reason_code.clone()),
                json!({"until_ms": rb.until_ms.map(|u| json!({"v": u, "as": "time"}))}),
                "neutral".to_string(),
            ),
        }
    } else {
        (
            "fleet.current".to_string(),
            None,
            json!({
                "current": total,
                "total": total,
                "version": facts.local_version,
            }),
            "neutral".to_string(),
        )
    };

    let revision = hash_revision(&label_key, &tone, &args, &machines);
    Some(FleetView {
        label_key,
        reason_code,
        args,
        tone,
        machines,
        revision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::log_level::{StandbyRef, UpdateReasonCode, ALL_UPDATE_REASON_CODES};

    fn m(mid: &str, name: &str, version: &str, older: bool, away: bool, draining: bool) -> FleetMachineFact {
        FleetMachineFact {
            mid: mid.into(),
            name: name.into(),
            version: version.into(),
            older,
            away,
            draining: draining.then(|| ("build".into(), "abc1234".into(), 20_000)),
        }
    }

    #[test]
    fn single_machine_draws_nothing_unless_downgrade_or_probation() {
        let f = FleetFacts {
            local_version: "0.18.2".into(),
            machines: vec![m("m1", "Desktop", "0.18.2", false, false, false)],
            ..Default::default()
        };
        assert!(fleet_of(&f).is_none(), "single machine fleet bar must be omitted");

        // Downgrade refusal still surfaces even on one machine.
        let mut f_down = f.clone();
        f_down.downgrade = Some(DowngradeRefusal {
            reason_code: UpdateReasonCode::RefusedLogTooNew.as_str().into(),
            this_version: "0.18.1".into(),
            min_version: Some("0.18.3".into()),
            binary_read_max: 1,
            floor_level: 2,
        });
        let v = fleet_of(&f_down).unwrap();
        assert_eq!(v.label_key, "fleet.refused.log.too.new");
        assert_eq!(v.tone, "attention");
        assert_eq!(v.args["min_version"], "0.18.3");

        // Generic downgrade refusal when min_version is None.
        f_down.downgrade.as_mut().unwrap().min_version = None;
        let v_gen = fleet_of(&f_down).unwrap();
        assert_eq!(v_gen.label_key, "fleet.refused.log.too.new.generic");
        assert!(v_gen.args["min_version"].is_null());
    }

    #[test]
    fn all_fleet_states_emit_structured_keys_and_never_mark_draining_as_away() {
        // 1. All current
        let cur = FleetFacts {
            local_version: "0.18.2".into(),
            machines: vec![
                m("m1", "Desktop", "0.18.2", false, false, false),
                m("m2", "Laptop", "0.18.2", false, false, false),
                m("m3", "Lab Mac", "0.18.2", false, false, false),
            ],
            ..Default::default()
        };
        let v_cur = fleet_of(&cur).unwrap();
        assert_eq!(v_cur.label_key, "fleet.current");
        assert_eq!(v_cur.tone, "neutral");
        assert_eq!((v_cur.args["current"].as_u64(), v_cur.args["total"].as_u64()), (Some(3), Some(3)));

        // 2. Rolling update
        let roll = FleetFacts {
            local_version: "0.18.2".into(),
            machines: vec![
                m("m1", "Desktop", "0.18.2", false, false, false),
                m("m2", "Laptop", "0.18.1", true, false, false),
                m("m3", "Lab Mac", "0.18.2", false, false, false),
            ],
            ..Default::default()
        };
        let v_roll = fleet_of(&roll).unwrap();
        assert_eq!(v_roll.label_key, "fleet.rolling");
        assert_eq!(v_roll.args["next"], "Laptop");
        assert_eq!(v_roll.args["current"], 2);

        // 3. Draining machine (even if away flag set during socket drop) -> draining, NEVER away!
        let drain = FleetFacts {
            local_version: "0.18.2".into(),
            machines: vec![
                m("m1", "Desktop", "0.18.2", false, false, false),
                m("m2", "Laptop", "0.18.1", true, true, true),
            ],
            ..Default::default()
        };
        let v_drain = fleet_of(&drain).unwrap();
        assert_eq!(v_drain.label_key, "fleet.draining");
        assert_eq!(v_drain.args["machine"], "Laptop");
        let laptop_row = v_drain.machines.iter().find(|r| r.mid == "m2").unwrap();
        assert_eq!(laptop_row.state, "draining");
        assert_eq!(laptop_row.reason_code.as_deref(), Some("home.restarting"));

        // 4. Away machine holding fleet back -> neutral tone (NOT attention/error)
        let away = FleetFacts {
            local_version: "0.18.2".into(),
            machines: vec![
                m("m1", "Desktop", "0.18.2", false, false, false),
                m("m2", "Laptop", "0.18.1", true, true, false),
            ],
            ..Default::default()
        };
        let v_away = fleet_of(&away).unwrap();
        assert_eq!(v_away.label_key, "fleet.away.behind");
        assert_eq!(v_away.tone, "neutral");
        assert_eq!(v_away.args["machine"], "Laptop");
        assert_eq!(v_away.args["version"], "0.18.1");

        // 5. Lagging standby
        let lag = FleetFacts {
            local_version: "0.18.2".into(),
            machines: vec![
                m("m1", "Desktop", "0.18.2", false, false, false),
                m("m2", "Laptop", "0.18.2", false, false, false),
            ],
            raise_blocked: Some(RaiseBlocked {
                reason_code: UpdateReasonCode::StandbysNotReady.as_str().into(),
                target_level: 2,
                until_ms: None,
                lagging_standbys: vec![StandbyRef { mid: "m2".into(), name: "Laptop".into() }],
            }),
            ..Default::default()
        };
        let v_lag = fleet_of(&lag).unwrap();
        assert_eq!(v_lag.label_key, "fleet.standby.lagging");
        assert_eq!(v_lag.args["machine"], "Laptop");

        // 6. All exported keys are dot-spelled (no underscores, catalog-safe).
        for k in ALL_FLEET_LABEL_KEYS {
            assert!(!k.contains('_'), "catalog key must not contain underscore: {k}");
        }
        for code in ALL_UPDATE_REASON_CODES {
            assert!(!catalog_key(code).contains('_'));
        }
    }
}
