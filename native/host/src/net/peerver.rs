//! Peer version & capability reporting across linked hubs:
//! each peer reports its `version` (semver), `commit` (short SHA), and supported peer `features`
//! during `/far/ws` handshake, `machine_list`, and `home.state`, surfaced in Settings → Machines
//! and the `machine_list` MCP tool.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

/// This hub joins a message that came in parts (`peerws::TAG_PART`).
pub const PARTS: &str = "wireParts";
/// This hub types each numbered request once and in order (net/fartype.rs).
pub const TYPED: &str = "typedOnce";
/// This hub runs a `/far/rpc` body that comes twice once (net/once.rs).
pub const ONCE: &str = "once";
/// This hub keeps the terminals of a lost link for a while (term/mod.rs `KEPT`).
pub const KEPT: &str = "keptTerms";

/// Peer-to-peer capabilities supported by this hub build.
pub const PEER_FEATURES: &[&str] = &[
    "peerws",
    "peerwsV2",
    "peerDraining",
    "blobs",
    "keptChunks",
    "remoteKicad",
    "stagedBlobs",
    "designWatch",
    "sharedSettings",
    "binBlob",
    "farDelta",
    "async_home_pull",
    "far_bot_turn",
    "enterprise_sync",
    "reclaim_epoch",
    "peerModels",
    super::peerpack::FEATURE,
    PARTS,
    TYPED,
    ONCE,
    KEPT,
];

/// Capabilities a target hub MUST advertise before `home.move` commits any transfer,
/// guaranteeing Uberbot can never be stranded on an older Cloud Hub.
pub const REQUIRED_MOVE_CAPABILITIES: &[&str] = &[
    "async_home_pull",
    "far_bot_turn",
    "enterprise_sync",
    "reclaim_epoch",
];

/// Return which required move capabilities are absent from a peer's advertised list.
pub fn missing_move_capabilities(advertised: &[String]) -> Vec<&'static str> {
    REQUIRED_MOVE_CAPABILITIES
        .iter()
        .copied()
        .filter(|req| !advertised.iter().any(|f| f == req))
        .collect()
}

/// Human-readable description of a move capability for Settings → Machines (never raw wire IDs alone).
pub fn move_capability_label(cap: &str) -> &'static str {
    match cap {
        "async_home_pull" => "reliable move-back",
        "far_bot_turn" => "remote bot messaging",
        "enterprise_sync" => "Enterprise session sync",
        "reclaim_epoch" => "duplicate-copy protection",
        _ => "bot transfer support",
    }
}

/// Format missing capabilities as a plain-English comma list.
pub fn format_missing_capabilities(missing: &[&str]) -> String {
    let labels: Vec<&str> = missing.iter().map(|c| move_capability_label(c)).collect();
    match labels.as_slice() {
        [] => String::new(),
        [a] => (*a).to_string(),
        [a, b] => format!("{a} and {b}"),
        _ => {
            let (last, rest) = labels.split_last().unwrap();
            format!("{}, and {last}", rest.join(", "))
        }
    }
}

/// Supported `/far/ws` wire protocol version range.
pub const PROTO_MIN: u16 = 1;
pub const PROTO_MAX: u16 = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerInfo {
    pub version: String,
    pub commit: String,
    pub features: Vec<String>,
    pub seen_at: u64,
    #[serde(default)]
    pub proto_min: u16,
    #[serde(default)]
    pub proto_max: u16,
    #[serde(default)]
    pub log_read: u32,
    #[serde(default)]
    pub log_write: u32,
}

fn store() -> &'static Mutex<HashMap<(PathBuf, String), PeerInfo>> {
    static S: OnceLock<Mutex<HashMap<(PathBuf, String), PeerInfo>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Record a peer's reported version, commit, and capability list.
/// Returns `true` when the peer's version, commit, or feature set changed (or was newly recorded).
pub fn record(home: &Path, link: &str, version: &str, commit: &str, features: Vec<String>) -> bool {
    record_full(home, link, version, commit, features, 0, 0, 0, 0)
}

/// Record a peer's reported version, commit, capability list, and wire/log protocol versions.
/// Returns `true` when the peer's version, commit, or feature set changed (or was newly recorded).
#[allow(clippy::too_many_arguments)]
pub fn record_full(
    home: &Path,
    link: &str,
    version: &str,
    commit: &str,
    features: Vec<String>,
    proto_min: u16,
    proto_max: u16,
    log_read: u32,
    log_write: u32,
) -> bool {
    if link.is_empty() || (version.is_empty() && commit.is_empty() && features.is_empty()) {
        return false;
    }
    let version = version.trim().to_string();
    let short_commit: String = commit.chars().take(10).collect();
    let mut g = store().lock().unwrap();
    let key = (home.to_path_buf(), link.to_string());
    let changed = match g.get(&key) {
        Some(prev) => prev.version != version || prev.commit != short_commit || prev.features != features || prev.log_read != log_read || prev.log_write != log_write,
        None => true,
    };
    g.insert(
        key,
        PeerInfo {
            version,
            commit: short_commit,
            features,
            seen_at: now_s(),
            proto_min,
            proto_max,
            log_read,
            log_write,
        },
    );
    if changed {
        super::bump_enrich_state();
    }
    changed
}

/// Record from a JSON object carrying `version`, `commit`, `features`, and optional `proto`/`log`.
/// Returns `true` when the peer's version, commit, or feature set changed (or was newly recorded).
pub fn record_json(home: &Path, link: &str, v: &Value) -> bool {
    let ver = v["version"].as_str().unwrap_or("");
    let commit = v["commit"].as_str().unwrap_or("");
    let feats: Vec<String> = v["features"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect();
    let proto_min = v["proto"]["min"].as_u64().unwrap_or(0) as u16;
    let proto_max = v["proto"]["max"].as_u64().unwrap_or(0) as u16;
    let log_read = v["log"]["read"].as_u64().unwrap_or(0) as u32;
    let log_write = v["log"]["write"].as_u64().unwrap_or(0) as u32;
    record_full(home, link, ver, commit, feats, proto_min, proto_max, log_read, log_write)
}

/// Whether a recorded peer advertises a given capability feature.
pub fn has_feature(home: &Path, link: &str, feat: &str) -> bool {
    get(home, link).is_some_and(|p| p.features.iter().any(|f| f == feat))
}

pub fn get(home: &Path, link: &str) -> Option<PeerInfo> {
    store()
        .lock()
        .unwrap()
        .get(&(home.to_path_buf(), link.to_string()))
        .cloned()
}

pub fn forget(home: &Path, link: &str) {
    if store()
        .lock()
        .unwrap()
        .remove(&(home.to_path_buf(), link.to_string()))
        .is_some()
    {
        super::bump_enrich_state();
    }
}

/// Parse leading `major.minor.patch` numeric tuple from a version string like `0.16.0-dev`.
pub fn semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = core.split('.');
    let maj = parts.next()?.parse().ok()?;
    let min = parts.next().unwrap_or("0").parse().ok()?;
    let pat = parts.next().unwrap_or("0").parse().ok()?;
    Some((maj, min, pat))
}

/// True when the peer is behind `local_version` or missing any capability in `PEER_FEATURES`.
pub fn is_older(local_version: &str, peer: &PeerInfo) -> bool {
    if let (Some(loc), Some(rem)) = (semver_tuple(local_version), semver_tuple(&peer.version)) {
        if rem < loc {
            return true;
        }
    }
    PEER_FEATURES
        .iter()
        .any(|f| !peer.features.iter().any(|pf| pf == f))
}

/// Format a concise version label (`v0.16.0 (d0ac5f6)`) and whether the peer is older.
pub fn summary(local_version: &str, peer: &PeerInfo) -> (String, bool) {
    let older = is_older(local_version, peer);
    let mut label = String::new();
    if !peer.version.is_empty() {
        if peer.version.starts_with('v') {
            label.push_str(&peer.version);
        } else {
            label.push('v');
            label.push_str(&peer.version);
        }
    }
    let short: String = peer.commit.chars().take(7).collect();
    if !short.is_empty() && short != "unknown" {
        if !label.is_empty() {
            label.push(' ');
        }
        label.push('(');
        label.push_str(&short);
        label.push(')');
    }
    (label, older)
}

/// Attach `version`, `commit`, `features`, and `older` onto a linked-machine JSON object.
pub fn enrich_json(home: &Path, local_version: &str, link: &str, obj: &mut Value) {
    let Some(info) = get(home, link) else { return };
    let (label, older) = summary(local_version, &info);
    if !info.version.is_empty() {
        obj["version"] = json!(info.version);
    }
    if !info.commit.is_empty() {
        obj["commit"] = json!(info.commit);
    }
    obj["features"] = json!(info.features);
    obj["versionLabel"] = json!(label);
    if older {
        obj["older"] = json!(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_and_feature_comparison_detects_older_peers() {
        let full: Vec<String> = PEER_FEATURES.iter().map(|s| s.to_string()).collect();
        let current = PeerInfo {
            version: "0.16.0".into(),
            commit: "d0ac5f66b3".into(),
            features: full.clone(),
            seen_at: 1,
            ..Default::default()
        };
        assert!(!is_older("0.16.0", &current));
        let (lbl, older) = summary("0.16.0", &current);
        assert_eq!(lbl, "v0.16.0 (d0ac5f6)");
        assert!(!older);

        let older_ver = PeerInfo {
            version: "0.15.9".into(),
            commit: "1234567".into(),
            features: full,
            seen_at: 1,
            ..Default::default()
        };
        assert!(is_older("0.16.0", &older_ver));

        let missing_feat = PeerInfo {
            version: "0.16.0".into(),
            commit: "abcdef1".into(),
            features: vec!["peerws".into()],
            seen_at: 1,
            ..Default::default()
        };
        assert!(is_older("0.16.0", &missing_feat));
    }

}
