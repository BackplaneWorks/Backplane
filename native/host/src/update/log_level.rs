//! Expand-then-contract event-log schema versioning (`log.read` / `log.write`) and rolling-update
//! probation safety (`no_claim_on_probation`, Invariant I12).
//!
//! Rules:
//! - Every hub advertises `log.read` (highest schema version it can decode) and `log.write` (the level it emits).
//! - Persisted `<home>/log.level` lives outside the replaceable binary so a manual downgrade onto a newer log
//!   is refused in safe mode (`update.refused.log_too_new`).
//! - Raising `log.write` to `target` requires:
//!   1. `!on_probation` (`update.probation`)
//!   2. `target <= LOG_READ_MAX` (`update.raise.above_binary_max`)
//!   3. At least 24 hours (`SOAK_MS`) since the current build passed probation (`update.raise.soak_not_elapsed`)
//!   4. Every warm standby peer advertises `peer.log_read >= target` (`update.raise.standbys_not_ready`)
//! - Invariant I12 (`no_claim_on_probation`): a newly updated hub in its probation window must NEVER claim a bot lease.
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Highest event/op schema version this binary can safely read.
pub const LOG_READ_MAX: u32 = 2;
/// Default write level for a fresh home before expand-then-contract promotion.
pub const LOG_WRITE_DEFAULT: u32 = 1;
/// Mandatory post-good soak duration (24 hours) before raising `log.write`.
pub const SOAK_MS: u64 = 24 * 3600 * 1000;
/// Default guard probation duration (60 seconds) after a binary swap.
pub const DEFAULT_PROBATION_MS: u64 = 60_000;

/// Closed set of localization reason codes emitted by update/log-level/probation gates (zero hub prose).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateReasonCode {
    RefusedLogTooNew,
    Probation,
    SoakNotElapsed,
    StandbysNotReady,
    TargetAboveBinaryMax,
}

impl UpdateReasonCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RefusedLogTooNew => "update.refused.log_too_new",
            Self::Probation => "update.probation",
            Self::SoakNotElapsed => "update.raise.soak_not_elapsed",
            Self::StandbysNotReady => "update.raise.standbys_not_ready",
            Self::TargetAboveBinaryMax => "update.raise.above_binary_max",
        }
    }
}

/// Complete exported list of update reason codes for i18n catalog parity checks.
pub const ALL_UPDATE_REASON_CODES: &[&str] = &[
    UpdateReasonCode::RefusedLogTooNew.as_str(),
    UpdateReasonCode::Probation.as_str(),
    UpdateReasonCode::SoakNotElapsed.as_str(),
    UpdateReasonCode::StandbysNotReady.as_str(),
    UpdateReasonCode::TargetAboveBinaryMax.as_str(),
];

/// Persisted `<home>/log.level` state (kept outside the replaceable build directory).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLevelFile {
    pub write_level: u32,
    pub floor_level: u32,
    pub good_since_ms: u64,
    /// Release version that last raised `floor_level` (if known), surfaced to clients on downgrade refusal.
    #[serde(default)]
    pub min_version: Option<String>,
}

impl Default for LogLevelFile {
    fn default() -> Self {
        Self {
            write_level: LOG_WRITE_DEFAULT,
            floor_level: LOG_WRITE_DEFAULT,
            good_since_ms: 0,
            min_version: None,
        }
    }
}

/// Human-readable machine reference for lagging standby peers (never bare machine IDs in UI).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandbyRef {
    pub mid: String,
    pub name: String,
}

/// Peer `log.read` capability snapshot used by the expand-then-contract raise gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerReadLevel {
    pub mid: String,
    pub name: String,
    pub log_read: u32,
    pub is_standby: bool,
}

/// Structured downgrade refusal (clients localize from `reason_code` + `this_version` + `min_version`).
/// When `min_version` is `None`, clients render the generic "use a newer version" line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DowngradeRefusal {
    pub reason_code: String,
    pub this_version: String,
    pub min_version: Option<String>,
    pub binary_read_max: u32,
    pub floor_level: u32,
}

/// Structured block explaining why `log.write` cannot be raised yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RaiseBlocked {
    pub reason_code: String,
    pub target_level: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lagging_standbys: Vec<StandbyRef>,
}

/// Rolling-update probation state for Invariant I12 (`no_claim_on_probation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbationState {
    pub started_ms: u64,
    pub probation_ms: u64,
    pub proved_good: bool,
}

/// Structured refusal when a lease claim is blocked by probation (Invariant I12).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbationBlocked {
    pub reason_code: String,
    pub until_ms: u64,
}

impl ProbationState {
    pub fn new(started_ms: u64, probation_ms: u64) -> Self {
        Self {
            started_ms,
            probation_ms,
            proved_good: false,
        }
    }

    pub fn until_ms(&self) -> u64 {
        self.started_ms.saturating_add(self.probation_ms)
    }

    /// True while the build is still inside its probation window (fail-safe if clock went backwards).
    pub fn is_on_probation(&self, now_ms: u64) -> bool {
        if self.proved_good {
            return false;
        }
        now_ms < self.started_ms || now_ms < self.until_ms()
    }

    /// Invariant I12 (`no_claim_on_probation`): refuse bot lease claims while on probation.
    pub fn may_claim_lease(&self, now_ms: u64) -> Result<(), ProbationBlocked> {
        if self.is_on_probation(now_ms) {
            return Err(ProbationBlocked {
                reason_code: UpdateReasonCode::Probation.as_str().to_string(),
                until_ms: self.until_ms(),
            });
        }
        Ok(())
    }
}

pub fn level_path(home: &Path) -> PathBuf {
    home.join("log.level")
}

/// Load `<home>/log.level` (returns default v1 state if not yet written).
pub fn load(home: &Path) -> Result<LogLevelFile, String> {
    let p = level_path(home);
    match std::fs::read_to_string(&p) {
        Ok(raw) => serde_json::from_str(&raw).map_err(|e| format!("parse log.level: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LogLevelFile::default()),
        Err(e) => Err(format!("read log.level: {e}")),
    }
}

fn level_cache() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, (std::time::Instant, LogLevelFile)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, (std::time::Instant, LogLevelFile)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn level_refreshing() -> &'static std::sync::Mutex<std::collections::HashSet<PathBuf>> {
    static IN_FLIGHT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> = std::sync::OnceLock::new();
    IN_FLIGHT.get_or_init(Default::default)
}

/// Cached `load(home)` for hot request paths (`present::fleet::fleet_now`): serves the in-memory copy immediately
/// and is updated synchronously by `save(home, state)`. When a cached entry ages past 30 s under a Tokio runtime,
/// it returns the cached copy immediately (zero sync disk I/O on the async worker thread) and refreshes via
/// `spawn_blocking`, bumping `enrich_state` if the file changed on disk.
pub fn load_cached(home: &Path) -> Result<LogLevelFile, String> {
    const TTL: std::time::Duration = std::time::Duration::from_secs(30);
    let cached = level_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(home)
        .cloned();
    if let Some((at, f)) = cached {
        if at.elapsed() < TTL {
            return Ok(f);
        }
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let key = home.to_path_buf();
            let should_spawn = level_refreshing()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key.clone());
            if should_spawn {
                let prev = f.clone();
                rt.spawn_blocking(move || {
                    let loaded = load(&key);
                    if let Ok(fresh) = loaded {
                        let changed = fresh != prev;
                        let mut g = level_cache().lock().unwrap_or_else(|e| e.into_inner());
                        if g.len() > 64 {
                            g.retain(|_, (t, _)| t.elapsed() < TTL);
                        }
                        g.insert(key.clone(), (std::time::Instant::now(), fresh));
                        drop(g);
                        if changed {
                            crate::net::bump_enrich_state();
                        }
                    } else {
                        // Touch timestamp so a persistent read error does not spin spawn_blocking on every call.
                        let mut g = level_cache().lock().unwrap_or_else(|e| e.into_inner());
                        if let Some((t, _)) = g.get_mut(&key) {
                            *t = std::time::Instant::now();
                        }
                    }
                    level_refreshing()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&key);
                });
            }
            return Ok(f);
        }
    }
    let f = load(home)?;
    let mut g = level_cache().lock().unwrap_or_else(|e| e.into_inner());
    if g.len() > 64 { g.retain(|_, (at, _)| at.elapsed() < TTL); }
    g.insert(home.to_path_buf(), (std::time::Instant::now(), f.clone()));
    Ok(f)
}

/// Atomically persist `<home>/log.level` with `sync_all()`.
pub fn save(home: &Path, state: &LogLevelFile) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| format!("create home dir: {e}"))?;
    let body = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    let tmp = home.join(format!(".log.level.tmp.{}", std::process::id()));
    let write_res = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(body.as_bytes())?;
            f.write_all(b"\n")?;
            f.sync_all()
        });
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write log.level: {e}"));
    }
    crate::plat::fs::rename(&tmp, &level_path(home)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("install log.level: {e}")
    })?;
    level_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(home.to_path_buf(), (std::time::Instant::now(), state.clone()));
    crate::net::bump_enrich_state();
    Ok(())
}

/// Startup safe-mode check: refuse to start normally if persisted `floor_level` exceeds this binary's `LOG_READ_MAX`.
/// Carries `min_version` (from persisted `log.level` if recorded, else `None` so clients say "use a newer version").
pub fn check_startup_floor(
    floor_level: u32,
    binary_read_max: u32,
    this_version: &str,
    min_version: Option<String>,
) -> Result<(), DowngradeRefusal> {
    if floor_level > binary_read_max {
        return Err(DowngradeRefusal {
            reason_code: UpdateReasonCode::RefusedLogTooNew.as_str().to_string(),
            this_version: this_version.to_string(),
            min_version,
            binary_read_max,
            floor_level,
        });
    }
    Ok(())
}

/// Expand-then-contract gate for raising `log.write` from `cur.write_level` to `target_level`.
pub fn can_raise_write_level(
    cur: &LogLevelFile,
    target_level: u32,
    binary_read_max: u32,
    now_ms: u64,
    probation: &ProbationState,
    peers: &[PeerReadLevel],
) -> Result<(), RaiseBlocked> {
    if target_level <= cur.write_level {
        return Ok(());
    }
    if probation.is_on_probation(now_ms) {
        return Err(RaiseBlocked {
            reason_code: UpdateReasonCode::Probation.as_str().to_string(),
            target_level,
            until_ms: Some(probation.until_ms()),
            lagging_standbys: Vec::new(),
        });
    }
    if target_level > binary_read_max {
        return Err(RaiseBlocked {
            reason_code: UpdateReasonCode::TargetAboveBinaryMax.as_str().to_string(),
            target_level,
            until_ms: None,
            lagging_standbys: Vec::new(),
        });
    }
    let ready_at = cur.good_since_ms.saturating_add(SOAK_MS);
    if cur.good_since_ms == 0 || now_ms < ready_at {
        return Err(RaiseBlocked {
            reason_code: UpdateReasonCode::SoakNotElapsed.as_str().to_string(),
            target_level,
            until_ms: (cur.good_since_ms > 0).then_some(ready_at),
            lagging_standbys: Vec::new(),
        });
    }
    let lagging: Vec<StandbyRef> = peers
        .iter()
        .filter(|p| p.is_standby && p.log_read < target_level)
        .map(|p| StandbyRef {
            mid: p.mid.clone(),
            name: if p.name.is_empty() { p.mid.clone() } else { p.name.clone() },
        })
        .collect();
    if !lagging.is_empty() {
        return Err(RaiseBlocked {
            reason_code: UpdateReasonCode::StandbysNotReady.as_str().to_string(),
            target_level,
            until_ms: None,
            lagging_standbys: lagging,
        });
    }
    Ok(())
}

/// Attempt to raise `log.write` (and advance `floor_level`), persisting atomically if all gates pass.
#[allow(clippy::too_many_arguments)]
pub fn try_raise_write_level(
    home: &Path,
    target_level: u32,
    binary_read_max: u32,
    this_version: &str,
    now_ms: u64,
    probation: &ProbationState,
    peers: &[PeerReadLevel],
) -> Result<LogLevelFile, Result<RaiseBlocked, String>> {
    let mut cur = load(home).map_err(Err)?;
    if let Err(blocked) = can_raise_write_level(&cur, target_level, binary_read_max, now_ms, probation, peers) {
        return Err(Ok(blocked));
    }
    if target_level > cur.write_level {
        cur.write_level = target_level;
        if target_level > cur.floor_level {
            cur.floor_level = target_level;
            cur.min_version = (!this_version.is_empty()).then(|| this_version.to_string());
        }
        save(home, &cur).map_err(Err)?;
    }
    Ok(cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downgrade_refused_when_persisted_floor_exceeds_binary_read_max() {
        let err = check_startup_floor(3, 2, "0.16.4", Some("0.18.0".into())).unwrap_err();
        assert_eq!(err.reason_code, "update.refused.log_too_new");
        assert_eq!(err.this_version, "0.16.4");
        assert_eq!(err.min_version.as_deref(), Some("0.18.0"));
        assert_eq!(err.binary_read_max, 2);
        assert_eq!(err.floor_level, 3);
        let err_unknown = check_startup_floor(3, 2, "0.16.4", None).unwrap_err();
        assert_eq!(err_unknown.min_version, None);
        assert!(check_startup_floor(2, 2, "0.16.4", None).is_ok());
    }

    #[test]
    fn no_claim_on_probation_enforces_i12_and_exports_reason_code() {
        let mut p = ProbationState::new(10_000, DEFAULT_PROBATION_MS);
        let err = p.may_claim_lease(25_000).unwrap_err();
        assert_eq!(err.reason_code, "update.probation");
        assert_eq!(err.until_ms, 70_000);
        // Backwards clock jump also fails safe (stays on probation).
        assert!(p.may_claim_lease(5_000).is_err());
        // After probation deadline passes, lease claim is allowed.
        assert!(p.may_claim_lease(70_000).is_ok());
        // Or once explicitly proved good.
        p.proved_good = true;
        assert!(p.may_claim_lease(11_000).is_ok());
    }

    #[test]
    fn expand_then_contract_requires_probation_clear_24h_soak_and_all_standbys_ready() {
        let home = crate::plat::tmp::dir("log-level-gate");
        let t0 = 1_000_000u64;
        let base = LogLevelFile {
            write_level: 1,
            floor_level: 1,
            good_since_ms: t0,
            min_version: None,
        };
        save(&home, &base).unwrap();

        let standby_old = vec![PeerReadLevel { mid: "standby-1".into(), name: "Laptop".into(), log_read: 1, is_standby: true }];
        let standby_ready = vec![PeerReadLevel { mid: "standby-1".into(), name: "Laptop".into(), log_read: 2, is_standby: true }];

        // 1. Blocked while on probation.
        let prob = ProbationState::new(t0 + SOAK_MS, DEFAULT_PROBATION_MS);
        let b1 = can_raise_write_level(&base, 2, 2, t0 + SOAK_MS + 1_000, &prob, &standby_ready).unwrap_err();
        assert_eq!(b1.reason_code, "update.probation");

        // 2. Blocked before 24h post-good soak elapses.
        let clear = ProbationState { started_ms: t0, probation_ms: DEFAULT_PROBATION_MS, proved_good: true };
        let b2 = can_raise_write_level(&base, 2, 2, t0 + SOAK_MS - 1, &clear, &standby_ready).unwrap_err();
        assert_eq!(b2.reason_code, "update.raise.soak_not_elapsed");
        assert_eq!(b2.until_ms, Some(t0 + SOAK_MS));

        // 3. Blocked while any warm standby has log_read < target (reports structured {mid, name}).
        let b3 = can_raise_write_level(&base, 2, 2, t0 + SOAK_MS, &clear, &standby_old).unwrap_err();
        assert_eq!(b3.reason_code, "update.raise.standbys_not_ready");
        assert_eq!(b3.lagging_standbys, vec![StandbyRef { mid: "standby-1".into(), name: "Laptop".into() }]);

        // 4. Succeeds and persists floor_level = 2 + min_version once probation cleared, 24h elapsed, and all standbys ready.
        let raised = try_raise_write_level(&home, 2, 2, "0.17.0", t0 + SOAK_MS, &clear, &standby_ready).unwrap();
        assert_eq!(raised.write_level, 2);
        assert_eq!(raised.floor_level, 2);
        assert_eq!(raised.min_version.as_deref(), Some("0.17.0"));
        assert_eq!(load(&home).unwrap(), raised);
        assert_eq!(load_cached(&home).unwrap(), raised, "save must update load_cached immediately");
        assert!(ALL_UPDATE_REASON_CODES.contains(&"update.refused.log_too_new"));
        assert!(ALL_UPDATE_REASON_CODES.contains(&"update.probation"));
    }

    #[tokio::test]
    async fn load_cached_stale_while_revalidate_refreshes_in_background() {
        let home = crate::plat::tmp::dir("log-level-swr");
        let v1 = LogLevelFile { write_level: 1, floor_level: 1, good_since_ms: 100, min_version: None };
        save(&home, &v1).unwrap();
        assert_eq!(load_cached(&home).unwrap(), v1);

        // Simulate external disk update without calling save(), and age the cache entry past 30s TTL.
        let v2 = LogLevelFile { write_level: 2, floor_level: 2, good_since_ms: 200, min_version: Some("0.18.0".into()) };
        std::fs::write(level_path(&home), serde_json::to_string(&v2).unwrap()).unwrap();
        {
            let mut g = level_cache().lock().unwrap();
            let p: &Path = &home;
            if let Some((at, _)) = g.get_mut(p) {
                *at = std::time::Instant::now() - std::time::Duration::from_secs(60);
            }
        }
        // Must return cached v1 immediately (no sync disk read) and kick off background refresh.
        assert_eq!(load_cached(&home).unwrap(), v1);
        for _ in 0..100 {
            if load_cached(&home).unwrap() == v2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(load_cached(&home).unwrap(), v2, "background refresh must populate updated log.level");
        let _ = std::fs::remove_dir_all(&home);
    }
}
