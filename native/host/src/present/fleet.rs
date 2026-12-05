//! Pure one-line fleet version bar projection (`fleet_of`) and live hub fact gatherer (`fleet_now`).
//!
//! Emits structured `{label_key, reason_code?, args: [{k, v, as?}], tone, machines[], revision}` with
//! dot-spelled catalog keys (zero hub-written sentences), matching `net::presence`'s exact `args` shape
//! so all four clients share one catalog decoder.
//!
//! Returns `None` (`Value::Null` from `fleet_now`) when there is only one machine (a fleet bar for one
//! computer is noise; during its own update the presence line says `home.restarting`).
use crate::hub::Hub;
use crate::update::log_level::{
    check_startup_floor, load as load_log_level, DowngradeRefusal, ProbationBlocked, RaiseBlocked,
    LOG_READ_MAX,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;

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

/// Typed placeholder arg matching `net::presence`'s `[{k, v, as?}]` wire shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FleetArg {
    pub k: String,
    pub v: Value,
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub as_kind: Option<String>,
}

fn arg_str(k: &str, v: impl Into<String>) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: Value::String(v.into()),
        as_kind: None,
    }
}

fn arg_num(k: &str, v: usize) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: json!(v),
        as_kind: None,
    }
}

fn arg_time(k: &str, ms: u64) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: json!(ms),
        as_kind: Some("time".to_string()),
    }
}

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
    pub args: Vec<FleetArg>,
    /// `"neutral"` | `"attention"`
    pub tone: String,
    pub machines: Vec<FleetMachineRow>,
    pub revision: String,
}

fn hash_revision(label_key: &str, tone: &str, args: &[FleetArg], machines: &[FleetMachineRow]) -> String {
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
/// - `args` uses the exact `[{k, v, as?}]` contract (`current`, `total`, `version`, `next`,
///   `machine`, `until`, `this`, `min`); machine IDs live only on `machines[]`, never in `args`.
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
        if let Some(ref min_v) = d.min_version {
            (
                "fleet.refused.log.too.new".to_string(),
                Some(d.reason_code.clone()),
                vec![arg_str("this", &d.this_version), arg_str("min", min_v)],
                "attention".to_string(),
            )
        } else {
            (
                "fleet.refused.log.too.new.generic".to_string(),
                Some(d.reason_code.clone()),
                vec![arg_str("this", &d.this_version)],
                "attention".to_string(),
            )
        }
    } else if let Some(ref p) = facts.probation {
        (
            "fleet.probation".to_string(),
            Some(p.reason_code.clone()),
            vec![arg_time("until", p.until_ms)],
            "neutral".to_string(),
        )
    } else if total <= 1 {
        // One machine only: draw nothing (a fleet bar for one computer is noise).
        return None;
    } else if let Some(draining) = sorted.iter().find(|m| m.draining.is_some()) {
        (
            "fleet.draining".to_string(),
            Some("home.restarting".to_string()),
            vec![
                arg_str("machine", &draining.name),
                arg_num("current", current),
                arg_num("total", total),
                arg_str("version", &facts.local_version),
            ],
            "neutral".to_string(),
        )
    } else if let Some(next_online) = sorted.iter().find(|m| m.older && !m.away) {
        (
            "fleet.rolling".to_string(),
            None,
            vec![
                arg_num("current", current),
                arg_num("total", total),
                arg_str("version", &facts.local_version),
                arg_str("next", &next_online.name),
            ],
            "neutral".to_string(),
        )
    } else if let Some(away_behind) = sorted.iter().find(|m| m.away && m.older) {
        (
            "fleet.away.behind".to_string(),
            None,
            vec![
                arg_str("machine", &away_behind.name),
                arg_str("version", &away_behind.version),
            ],
            "neutral".to_string(),
        )
    } else if let Some(ref rb) = facts.raise_blocked {
        match rb.reason_code.as_str() {
            "update.raise.standbys_not_ready" => {
                let first = rb.lagging_standbys.first();
                (
                    "fleet.standby.lagging".to_string(),
                    Some(rb.reason_code.clone()),
                    vec![arg_str("machine", first.map(|s| s.name.as_str()).unwrap_or(""))],
                    "neutral".to_string(),
                )
            }
            _ => {
                let mut a = Vec::new();
                if let Some(until) = rb.until_ms {
                    a.push(arg_time("until", until));
                }
                (
                    "fleet.soak".to_string(),
                    Some(rb.reason_code.clone()),
                    a,
                    "neutral".to_string(),
                )
            }
        }
    } else {
        (
            "fleet.current".to_string(),
            None,
            vec![
                arg_num("current", total),
                arg_num("total", total),
                arg_str("version", &facts.local_version),
            ],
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

/// Gather live fleet facts from `hub` (`peerver`, `peerws::drain_info`, `mirrors`, `log.level`)
/// and return the serialized `FleetView` (or `Value::Null` when there is nothing to draw).
pub async fn fleet_now(hub: &Arc<Hub>) -> Value {
    let local_name = crate::plat::hub::hostname();
    let mut machines = vec![FleetMachineFact {
        mid: "local".to_string(),
        name: local_name,
        version: hub.cfg.version.clone(),
        older: false,
        away: false,
        draining: None,
    }];

    let m = hub.mirrors();
    for (link, name) in m.names() {
        let peer_info = crate::net::peerver::get(&hub.cfg.home, &link);
        let version = peer_info.as_ref().map(|p| p.version.clone()).unwrap_or_default();
        let older = peer_info
            .as_ref()
            .is_some_and(|p| crate::net::peerver::is_older(&hub.cfg.version, p));
        let away = m.away_since(&link).is_some();
        let draining = crate::net::peerws::drain_info(&hub.cfg.home, &link);
        machines.push(FleetMachineFact {
            mid: link,
            name,
            version,
            older,
            away,
            draining,
        });
    }

    let downgrade = load_log_level(&hub.cfg.home).ok().and_then(|f| {
        check_startup_floor(f.floor_level, LOG_READ_MAX, &hub.cfg.version, f.min_version).err()
    });

    let facts = FleetFacts {
        local_version: hub.cfg.version.clone(),
        machines,
        probation: None,
        downgrade,
        raise_blocked: None,
    };

    match fleet_of(&facts) {
        Some(view) => serde_json::to_value(view).unwrap_or(Value::Null),
        None => Value::Null,
    }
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

    fn find_arg<'a>(args: &'a [FleetArg], k: &str) -> Option<&'a FleetArg> {
        args.iter().find(|a| a.k == k)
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
        assert_eq!(find_arg(&v.args, "this").unwrap().v, "0.18.1");
        assert_eq!(find_arg(&v.args, "min").unwrap().v, "0.18.3");

        // Generic downgrade refusal when min_version is None.
        f_down.downgrade.as_mut().unwrap().min_version = None;
        let v_gen = fleet_of(&f_down).unwrap();
        assert_eq!(v_gen.label_key, "fleet.refused.log.too.new.generic");
        assert!(find_arg(&v_gen.args, "min").is_none());
    }

    #[test]
    fn all_fleet_states_emit_presence_shaped_args_and_never_mark_draining_as_away() {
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
        assert_eq!(find_arg(&v_cur.args, "current").unwrap().v, 3);
        assert_eq!(find_arg(&v_cur.args, "total").unwrap().v, 3);
        assert_eq!(find_arg(&v_cur.args, "version").unwrap().v, "0.18.2");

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
        assert_eq!(find_arg(&v_roll.args, "next").unwrap().v, "Laptop");
        assert_eq!(find_arg(&v_roll.args, "current").unwrap().v, 2);
        assert!(find_arg(&v_roll.args, "next_mid").is_none(), "ids must not appear in args");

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
        assert_eq!(find_arg(&v_drain.args, "machine").unwrap().v, "Laptop");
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
        assert_eq!(find_arg(&v_away.args, "machine").unwrap().v, "Laptop");
        assert_eq!(find_arg(&v_away.args, "version").unwrap().v, "0.18.1");

        // 5. Probation uses typed `{k: "until", v: <ms>, as: "time"}`
        let prob = FleetFacts {
            local_version: "0.18.2".into(),
            machines: vec![m("m1", "Desktop", "0.18.2", false, false, false)],
            probation: Some(ProbationBlocked {
                reason_code: UpdateReasonCode::Probation.as_str().into(),
                until_ms: 99_000,
            }),
            ..Default::default()
        };
        let v_prob = fleet_of(&prob).unwrap();
        assert_eq!(v_prob.label_key, "fleet.probation");
        let until_arg = find_arg(&v_prob.args, "until").unwrap();
        assert_eq!(until_arg.v, 99_000);
        assert_eq!(until_arg.as_kind.as_deref(), Some("time"));

        // 6. Lagging standby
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
        assert_eq!(find_arg(&v_lag.args, "machine").unwrap().v, "Laptop");

        // 7. All exported keys are dot-spelled (no underscores, catalog-safe).
        for k in ALL_FLEET_LABEL_KEYS {
            assert!(!k.contains('_'), "catalog key must not contain underscore: {k}");
        }
        for code in ALL_UPDATE_REASON_CODES {
            assert!(!catalog_key(code).contains('_'));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_hub_fleet_now_reports_draining_peer_by_name() {
        use crate::net::{
            farstore::FarStore,
            farsync::FarSync,
            peering::tests::{know, link_by_code, node_extra},
            peerws,
        };
        use std::time::Duration;

        let a = node_extra("fleet-now-a", false, false, None).await;
        let b = node_extra("fleet-now-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link_id = link_by_code(&b, &a).await;

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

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
        let conn = tokio::spawn(peerws::connect_outbound(a.hub.clone(), sa, link_id.clone(), url_b));
        for _ in 0..50 {
            if peerws::connected(&a.home, &link_id) && peerws::connected(&b.home, &link_id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(peerws::connected(&a.home, &link_id));

        // Register B's human name on A's mirrors (as mirror sync does) and verify all-current fleet_now.
        let lid = link_id.clone();
        a.hub.mirrors().set_names(Arc::new(move || vec![(lid.clone(), "Lab Mac".into())]));
        let v_ok = fleet_now(&a.hub).await;
        assert_eq!(v_ok["label_key"], "fleet.current", "{v_ok}");

        // B announces planned restart over /far/ws -> A's fleet_now reports fleet.draining naming Lab Mac.
        peerws::announce_draining(&b.home, "build", "20261205-abc1234", 1000, 30_000);
        for _ in 0..50 {
            if peerws::is_draining(&a.home, &link_id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let v_drain = fleet_now(&a.hub).await;
        assert_eq!(v_drain["label_key"], "fleet.draining", "{v_drain}");
        assert_eq!(v_drain["args"][0]["k"], "machine");
        assert_eq!(v_drain["args"][0]["v"], "Lab Mac");
        assert_eq!(v_drain["tone"], "neutral");

        conn.abort();
        srv.abort();
    }
}
