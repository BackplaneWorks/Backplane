//! Pure one-line fleet version bar projection (`fleet_of`) and live hub fact gatherer (`fleet_now`).
//!
//! Emits structured `{label_key, reason_code?, args: [{k, v, as?}], tone, machines[], revision}` with
//! dot-spelled catalog keys (zero hub-written sentences), matching `net::presence`'s exact `args` shape
//! so all four clients share one catalog decoder.
//!
//! Returns `None` (`Value::Null` from `fleet_now`) when there is only one machine (a fleet bar for one
//! computer is noise; during its own update the presence line says `home.restarting`).
use crate::hub::Hub;
use crate::net::peerver::semver_tuple;
use crate::update::log_level::{
    can_raise_write_level, check_startup_floor, load_cached as load_log_level, DowngradeRefusal,
    PeerReadLevel, ProbationBlocked, ProbationState, RaiseBlocked, DEFAULT_PROBATION_MS,
    LOG_READ_MAX,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[path = "delivery.rs"]
pub mod delivery;
#[path = "mem_conflict.rs"]
pub mod mem_conflict;
#[path = "prompts.rs"]
pub mod prompts;

/// Register the hub-side RPCs for Milestone 5/6 projections (`bot.memory.conflicts`,
/// `bot.memory.resolve`, `prompt.second_machine.get`, `prompt.second_machine.act`) and bind
/// the hub into `net::farsend` so outgoing-message delivery badges resolve live machine names.
pub fn install_rpcs(hub: &Arc<Hub>) {
    crate::net::farsend::bind_hub(hub);
    hub.register_rpc(Arc::new(mem_conflict::Rpc));
    hub.register_rpc(Arc::new(prompts::PromptRpc));
}

/// Canonical dot-spelled catalog key conversion (`_` -> `.`).
pub fn catalog_key(code: &str) -> String {
    code.replace('_', ".")
}

/// Complete exported list of fleet bar label keys for `en`/`es`/`ja` catalog parity tests.
pub const ALL_FLEET_LABEL_KEYS: &[&str] = &[
    "fleet.current",
    "fleet.rolling",
    "fleet.local.behind",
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
    "fleet.machine.unknown",
];

/// Typed placeholder arg matching `net::presence`'s `[{k, v, as?, currency?}]` wire shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FleetArg {
    pub k: String,
    pub v: Value,
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub as_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
}

pub(crate) fn arg_str(k: &str, v: impl Into<String>) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: Value::String(v.into()),
        as_kind: None,
        currency: None,
    }
}

pub(crate) fn arg_num(k: &str, v: usize) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: json!(v),
        as_kind: None,
        currency: None,
    }
}

pub(crate) fn arg_time(k: &str, ms: u64) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: json!(ms),
        as_kind: Some("time".to_string()),
        currency: None,
    }
}

/// A moment that may be days away (a grant's end): `as: "datetime"`, unix ms. A client writes the day too (`as: "time"` is a clock time alone).
pub(crate) fn arg_datetime(k: &str, ms: u64) -> FleetArg {
    FleetArg { k: k.to_string(), v: json!(ms), as_kind: Some("datetime".to_string()), currency: None }
}

pub(crate) fn arg_money(k: &str, cents: Value, currency: impl Into<String>) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: cents,
        as_kind: Some("money".to_string()),
        currency: Some(currency.into()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FleetMachineFact {
    pub mid: String,
    pub name: String,
    /// Semver string reported by this machine; empty when never reported yet (`unknown`).
    pub version: String,
    pub is_local: bool,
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
    /// `"current"` | `"older"` | `"draining"` | `"away"` | `"unknown"`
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

/// Find the newest valid semver across all machines in the fleet (fallback to `local_version`).
fn newest_fleet_version(local_version: &str, machines: &[FleetMachineFact]) -> String {
    let mut best_ver = local_version.trim().to_string();
    let mut best_tup = semver_tuple(&best_ver);
    for m in machines {
        let v = m.version.trim();
        if v.is_empty() {
            continue;
        }
        if let Some(t) = semver_tuple(v) {
            if best_tup.is_none_or(|cur| t > cur) {
                best_tup = Some(t);
                best_ver = v.to_string();
            }
        }
    }
    best_ver
}

/// True when `version` is known (non-empty, parseable semver) and strictly behind `target_version`.
fn is_behind(version: &str, target_version: &str) -> bool {
    match (semver_tuple(version), semver_tuple(target_version)) {
        (Some(v), Some(t)) => v < t,
        _ => false,
    }
}

/// Pure fleet version bar projection.
///
/// - Target version = newest version seen across the entire fleet (local + peers); local can be `older`.
/// - Peers with an unknown (empty) version are marked `"unknown"` (`fleet.machine.unknown`) and excluded
///   from behind/current counts so no state ever prints a blank version.
/// - Returns `None` for single-machine setups (`machines.len() <= 1`) unless a downgrade refusal
///   or active probation requires surfacing.
/// - Draining/restarting machines always show `"draining"` ("back shortly"), never `"away"`.
/// - Away machines holding the fleet back use `"neutral"` tone (not an error tone).
/// - `args` uses the exact `[{k, v, as?}]` contract (`current`, `total`, `version`, `next`,
///   `machine`, `until`, `this`, `min`); machine IDs live only on `machines[]`, never in `args`.
pub fn fleet_of(facts: &FleetFacts) -> Option<FleetView> {
    prof!("present.fleet");
    let mut sorted = facts.machines.clone();
    sorted.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.mid.cmp(&b.mid)));

    let target_version = newest_fleet_version(&facts.local_version, &sorted);

    let machines: Vec<FleetMachineRow> = sorted
        .iter()
        .map(|m| {
            let unknown = m.version.trim().is_empty();
            let older = !unknown && is_behind(&m.version, &target_version);
            let (state, reason_code, label_key) = if m.draining.is_some() {
                ("draining", Some("home.restarting".to_string()), "fleet.machine.draining")
            } else if unknown {
                ("unknown", None, "fleet.machine.unknown")
            } else if m.away {
                ("away", None, "fleet.machine.away")
            } else if older {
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

    // Known-version machines participate in the `current of total` count.
    let known_total = sorted.iter().filter(|m| !m.version.trim().is_empty()).count();
    let current = sorted
        .iter()
        .filter(|m| {
            !m.version.trim().is_empty()
                && !is_behind(&m.version, &target_version)
                && !m.away
                && m.draining.is_none()
        })
        .count();

    let local_behind = sorted
        .iter()
        .find(|m| m.is_local && !m.version.trim().is_empty() && is_behind(&m.version, &target_version));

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
    } else if sorted.len() <= 1 {
        // One machine only: draw nothing (a fleet bar for one computer is noise).
        return None;
    } else if let Some(draining) = sorted.iter().find(|m| m.draining.is_some()) {
        (
            "fleet.draining".to_string(),
            Some("home.restarting".to_string()),
            vec![
                arg_str("machine", &draining.name),
                arg_num("current", current),
                arg_num("total", known_total),
                arg_str("version", &target_version),
            ],
            "neutral".to_string(),
        )
    } else if let Some(loc) = local_behind {
        // This computer itself is behind the newest version in the fleet.
        (
            "fleet.local.behind".to_string(),
            None,
            vec![
                arg_str("this", &loc.version),
                arg_str("version", &target_version),
                arg_num("current", current),
                arg_num("total", known_total),
            ],
            "neutral".to_string(),
        )
    } else if let Some(next_online) = sorted
        .iter()
        .find(|m| !m.version.trim().is_empty() && is_behind(&m.version, &target_version) && !m.away)
    {
        (
            "fleet.rolling".to_string(),
            None,
            vec![
                arg_num("current", current),
                arg_num("total", known_total),
                arg_str("version", &target_version),
                arg_str("next", &next_online.name),
            ],
            "neutral".to_string(),
        )
    } else if let Some(away_behind) = sorted
        .iter()
        .find(|m| m.away && !m.version.trim().is_empty() && is_behind(&m.version, &target_version))
    {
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
                arg_num("current", known_total),
                arg_num("total", known_total),
                arg_str("version", &target_version),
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

/// Gather live fleet facts from `hub` (`peerver`, `peerws::drain_info`, `mirrors`, `update::log_level`)
/// and return the serialized `FleetView` (or `Value::Null` when there is nothing to draw).
pub async fn fleet_now(hub: &Arc<Hub>) -> Value {
    let local_name = crate::net::botnet::name().await;
    let home_link = serde_json::from_str::<Value>(&hub.setting_lean("home.at").await.unwrap_or_default())
        .ok()
        .and_then(|v| v["link"].as_str().map(str::to_string))
        .unwrap_or_default();
    fleet_now_with(hub, &local_name, &home_link)
}

/// Same as `fleet_now`, reusing the caller's already-read `local_name` and `home_link` without re-acquiring `model.read()` or `policies`.
pub(crate) fn fleet_now_with(hub: &Arc<Hub>, local_name: &str, home_link: &str) -> Value {
    prof!("present.fleet.now");
    let now_ms = crate::hub::now_ms();
    let mut machines = vec![FleetMachineFact {
        mid: "local".to_string(),
        name: local_name.to_string(),
        version: hub.cfg.version.clone(),
        is_local: true,
        away: false,
        draining: None,
    }];

    let m = hub.mirrors();
    let mut peer_read_levels = Vec::new();
    for (link, name) in m.names() {
        let peer_info = crate::net::peerver::get(&hub.cfg.home, &link);
        let version = peer_info.as_ref().map(|p| p.version.clone()).unwrap_or_default();
        let away = m.away_since(&link).is_some();
        let draining = crate::net::peerws::drain_info(&hub.cfg.home, &link);
        if let Some(ref pi) = peer_info {
            if pi.log_read > 0 {
                peer_read_levels.push(PeerReadLevel {
                    mid: link.clone(),
                    name: name.clone(),
                    log_read: pi.log_read,
                    is_standby: true,
                });
            }
        }
        machines.push(FleetMachineFact {
            mid: link,
            name,
            version,
            is_local: false,
            away,
            draining,
        });
    }

    let level_file = load_log_level(&hub.cfg.home).ok();
    let downgrade = level_file.as_ref().and_then(|f| {
        check_startup_floor(f.floor_level, LOG_READ_MAX, &hub.cfg.version, f.min_version.clone()).err()
    });

    // Live probation & expand-then-contract raise gate from `<home>/log.level` + peer `log_read`:
    // When `good_since_ms > 0` and `write_level < LOG_READ_MAX`, evaluate probation/soak/standby readiness.
    let mut probation: Option<ProbationBlocked> = None;
    let mut raise_blocked: Option<RaiseBlocked> = None;
    if let Some(ref lf) = level_file {
        let prob_state = if lf.good_since_ms == 0 && std::env::var_os("BACKPLANE_GUARD_PROBATION").is_some() {
            ProbationState::new(now_ms, DEFAULT_PROBATION_MS)
        } else {
            ProbationState {
                started_ms: lf.good_since_ms,
                probation_ms: DEFAULT_PROBATION_MS,
                proved_good: lf.good_since_ms > 0,
            }
        };
        if let Err(pb) = prob_state.may_claim_lease(now_ms) {
            if lf.good_since_ms == 0 && std::env::var_os("BACKPLANE_GUARD_PROBATION").is_some() {
                probation = Some(pb);
            }
        }
        if lf.write_level < LOG_READ_MAX && lf.good_since_ms > 0 {
            if let Err(rb) = can_raise_write_level(
                lf,
                LOG_READ_MAX,
                LOG_READ_MAX,
                now_ms,
                &prob_state,
                &peer_read_levels,
            ) {
                raise_blocked = Some(rb);
            }
        }
    }

    let facts = FleetFacts {
        local_version: hub.cfg.version.clone(),
        machines,
        probation,
        downgrade,
        raise_blocked,
    };

    match fleet_of(&facts) {
        // "N of N machines on V" is said only when every machine's version is known: while one has not said its version yet (just paired, just
        // started), a count that leaves it out would read "1 of 1" beside two machines. Nothing is drawn until it is known.
        Some(view) if view.label_key == "fleet.current" && view.machines.iter().any(|m| m.state == "unknown") => Value::Null,
        // nor while one of them does not answer: "2 of 2 machines on V" under "hub-b has not answered since 05:05" reads as all is well beside
        // what is not. The presence line says who does not answer; the calm count comes back when it does.
        Some(view) if view.label_key == "fleet.current" && view.machines.iter().any(|m| m.state == "away") => Value::Null,
        // the machine restarting is the one the bots live on: the presence line says exactly that ("hub-b is restarting · Bub will be back
        // shortly"), and a second line under it saying it again is noise
        Some(view) if view.label_key == "fleet.draining" && !home_link.is_empty() && view.machines.iter().any(|m| m.state == "draining" && m.mid == home_link) => Value::Null,
        Some(view) => with_calm(serde_json::to_value(view).unwrap_or(Value::Null)),
        None => Value::Null,
    }
}

/// The view with `calm`: true for the line that only says every machine is on one version. All clients (desktop, web, iOS, Android) hide
/// a calm line from the sidebar / home screen (phones still show it in Settings > Home machine); any non-calm line (an update rolling,
/// a machine restarting or behind, a refusal) is drawn in the sidebar / home screen.
pub fn with_calm(mut v: Value) -> Value {
    if v.is_object() { let calm = v["label_key"] == "fleet.current"; v["calm"] = json!(calm); }
    v
}

