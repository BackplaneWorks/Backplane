//! Warm bot migration: preflight verdicts, hash-chained incremental journal (`jl`) staging,
//! safe manifest validation (symlink/traversal rejection), and `Held -> Offered -> Held`
//! lease handoff.
//!
//! Keeps `docs/remote-architecture.md` §9.7 safe default: moves are manual and cooperative;
//! there is no automatic/unilateral takeover path unless explicitly opted in behind an arbiter.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};

/// Post-move reason code surfaced on a bot's row when a provider is not yet signed in on the target.
pub const POST_MOVE_PROVIDER_MISSING: &str = "bot.post_move.provider_missing";

/// Hub-side spelling rule converting wire `reason_code` (`_` separated) to client catalog `label_key` (`.` separated).
pub fn catalog_key(code: &str) -> String {
    code.replace('_', ".")
}

/// Closed set of preflight and move-failure reasons sharing the `presence.move.failed.<code>`
/// namespace with client UX catalogs so blocked preflight and failed move render identically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightReasonCode {
    TargetAway,
    TargetOnProbation,
    LogSchemaTooOld,
    ProtocolIncompatible,
    DiskFull,
    ProviderMissing,
    BotAlreadyMoving,
    ManifestUnsafePath,
    RestartedDuringMove,
    TransferFailed,
    NotPaired,
    /// too little memory free there for the bot's agents (a check older than the verdict makes, net/homemove.rs `reasons`)
    LowMemory,
    /// target hub is missing required bot-transfer capabilities (`async_home_pull`, `far_bot_turn`, `enterprise_sync`, `reclaim_epoch`)
    CapabilitiesMissing,
    /// Enterprise session sync to the target hub failed or target session remained revoked/inactive
    EnterpriseSyncFailed,
    /// target hub cannot call back to this computer over `/far/ws` or `/far/rpc`
    CallbackUnreachable,
}

impl PreflightReasonCode {
    pub fn as_str(self) -> &'static str {
        match self {
            PreflightReasonCode::TargetAway => "presence.move.failed.target_away",
            PreflightReasonCode::TargetOnProbation => "presence.move.failed.target_probation",
            PreflightReasonCode::LogSchemaTooOld => "presence.move.failed.log_too_old",
            PreflightReasonCode::ProtocolIncompatible => "presence.move.failed.proto_incompatible",
            PreflightReasonCode::DiskFull => "presence.move.failed.disk_full",
            PreflightReasonCode::ProviderMissing => "presence.move.failed.provider_missing",
            PreflightReasonCode::BotAlreadyMoving => "presence.move.failed.already_moving",
            PreflightReasonCode::ManifestUnsafePath => "presence.move.failed.unsafe_path",
            PreflightReasonCode::RestartedDuringMove => "presence.move.failed.restarted_during_move",
            PreflightReasonCode::TransferFailed => "presence.move.failed.transfer_failed",
            PreflightReasonCode::NotPaired => "presence.move.failed.not_paired",
            PreflightReasonCode::LowMemory => "presence.move.failed.low_memory",
            PreflightReasonCode::CapabilitiesMissing => "presence.move.failed.capabilities_missing",
            PreflightReasonCode::EnterpriseSyncFailed => "presence.move.failed.enterprise_sync_failed",
            PreflightReasonCode::CallbackUnreachable => "presence.move.failed.callback_unreachable",
        }
    }

    pub fn fix_hint_key(self) -> &'static str {
        match self {
            PreflightReasonCode::TargetAway => "presence.move.fix.wake_target",
            PreflightReasonCode::TargetOnProbation => "presence.move.fix.wait_update",
            PreflightReasonCode::LogSchemaTooOld => "presence.move.fix.update_target",
            PreflightReasonCode::ProtocolIncompatible => "presence.move.fix.update_target",
            PreflightReasonCode::DiskFull => "presence.move.fix.free_disk",
            PreflightReasonCode::ProviderMissing => "presence.move.fix.sign_in_provider",
            PreflightReasonCode::BotAlreadyMoving => "presence.move.fix.wait_move",
            PreflightReasonCode::ManifestUnsafePath => "presence.move.fix.check_files",
            PreflightReasonCode::RestartedDuringMove => "presence.move.fix.retry_move",
            PreflightReasonCode::TransferFailed => "presence.move.fix.retry_move",
            PreflightReasonCode::NotPaired => "presence.move.fix.pair_again",
            PreflightReasonCode::LowMemory => "presence.move.fix.free_memory",
            PreflightReasonCode::CapabilitiesMissing => "presence.move.fix.update_target",
            PreflightReasonCode::EnterpriseSyncFailed => "presence.move.fix.sync_enterprise",
            PreflightReasonCode::CallbackUnreachable => "presence.move.fix.check_callback",
        }
    }
}

/// Complete list of preflight and move-failure reason codes for client en/es/ja catalog parity tests.
pub const ALL_PREFLIGHT_REASON_CODES: &[&str] = &[
    "presence.move.failed.target_away",
    "presence.move.failed.target_probation",
    "presence.move.failed.log_too_old",
    "presence.move.failed.proto_incompatible",
    "presence.move.failed.disk_full",
    "presence.move.failed.provider_missing",
    "presence.move.failed.already_moving",
    "presence.move.failed.unsafe_path",
    "presence.move.failed.restarted_during_move",
    "presence.move.failed.transfer_failed",
    "presence.move.failed.not_paired",
    "presence.move.failed.low_memory",
    "presence.move.failed.capabilities_missing",
    "presence.move.failed.enterprise_sync_failed",
    "presence.move.failed.callback_unreachable",
];

/// Typed preflight argument matching `presence.args` (`{name, value, as?: "bytes"|"version"|"time"}`)
/// so clients can format numbers/bytes/versions per locale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightArg {
    pub name: String,
    pub value: serde_json::Value,
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub as_kind: Option<String>,
}

impl PreflightArg {
    pub fn text(name: &str, value: impl Into<String>) -> Self {
        Self {
            name: name.to_string(),
            value: serde_json::Value::String(value.into()),
            as_kind: None,
        }
    }

    pub fn bytes(name: &str, bytes: u64) -> Self {
        Self {
            name: name.to_string(),
            value: serde_json::json!(bytes),
            as_kind: Some("bytes".into()),
        }
    }

    pub fn version(name: &str, ver: impl Into<String>) -> Self {
        Self {
            name: name.to_string(),
            value: serde_json::Value::String(ver.into()),
            as_kind: Some("version".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightIssue {
    pub reason_code: String,
    pub label_key: String,
    pub fix_hint_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_move_reason_code: Option<String>,
    pub args: Vec<PreflightArg>,
}

impl PreflightIssue {
    pub fn new(
        code: PreflightReasonCode,
        post_move_reason_code: Option<String>,
        args: Vec<PreflightArg>,
    ) -> Self {
        let rc = code.as_str();
        Self {
            reason_code: rc.to_string(),
            label_key: catalog_key(rc),
            fix_hint_key: catalog_key(code.fix_hint_key()),
            post_move_reason_code,
            args,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightNeeds {
    pub bid: String,
    pub source_log_level: u32,
    pub source_proto_min: u32,
    pub source_proto_max: u32,
    pub required_disk_mb: u64,
    pub required_providers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetCapabilities {
    pub mid: String,
    pub name: String,
    pub online: bool,
    pub on_probation: bool,
    pub log_read_max: u32,
    pub proto_min: u32,
    pub proto_max: u32,
    pub free_disk_mb: u64,
    pub signed_in_providers: Vec<String>,
    pub move_in_progress: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightVerdict {
    pub ready: bool,
    pub reasons: Vec<PreflightIssue>,
    pub warnings: Vec<PreflightIssue>,
}

/// Pure preflight check comparing `log_read_max >= source_log_level` and overlapping
/// `proto` ranges (replacing `homemove.rs`'s strict equal `version && commit` lock!).
pub fn preflight_check(needs: &PreflightNeeds, target: &TargetCapabilities) -> PreflightVerdict {
    let mut reasons = Vec::new();
    let mut warnings = Vec::new();

    let machine_arg = PreflightArg::text("machine", &target.name);

    if !target.online {
        reasons.push(PreflightIssue::new(
            PreflightReasonCode::TargetAway,
            None,
            vec![machine_arg.clone()],
        ));
    }
    if target.on_probation {
        reasons.push(PreflightIssue::new(
            PreflightReasonCode::TargetOnProbation,
            None,
            vec![machine_arg.clone()],
        ));
    }
    if target.move_in_progress {
        reasons.push(PreflightIssue::new(
            PreflightReasonCode::BotAlreadyMoving,
            None,
            vec![machine_arg.clone()],
        ));
    }
    if target.log_read_max < needs.source_log_level {
        reasons.push(PreflightIssue::new(
            PreflightReasonCode::LogSchemaTooOld,
            None,
            vec![
                machine_arg.clone(),
                PreflightArg::version("needed", needs.source_log_level.to_string()),
                PreflightArg::version("found", target.log_read_max.to_string()),
            ],
        ));
    }
    let proto_overlap =
        target.proto_min <= needs.source_proto_max && needs.source_proto_min <= target.proto_max;
    if !proto_overlap {
        reasons.push(PreflightIssue::new(
            PreflightReasonCode::ProtocolIncompatible,
            None,
            vec![
                machine_arg.clone(),
                PreflightArg::version(
                    "needed",
                    format!("{}..={}", needs.source_proto_min, needs.source_proto_max),
                ),
                PreflightArg::version(
                    "found",
                    format!("{}..={}", target.proto_min, target.proto_max),
                ),
            ],
        ));
    }
    if target.free_disk_mb < needs.required_disk_mb {
        reasons.push(PreflightIssue::new(
            PreflightReasonCode::DiskFull,
            None,
            vec![
                machine_arg.clone(),
                PreflightArg::bytes("needed", needs.required_disk_mb.saturating_mul(1024 * 1024)),
                PreflightArg::bytes("found", target.free_disk_mb.saturating_mul(1024 * 1024)),
            ],
        ));
    }
    for prov in &needs.required_providers {
        if !target.signed_in_providers.iter().any(|p| p == prov) {
            warnings.push(PreflightIssue::new(
                PreflightReasonCode::ProviderMissing,
                Some(POST_MOVE_PROVIDER_MISSING.into()),
                vec![
                    machine_arg.clone(),
                    PreflightArg::text("provider", prov),
                ],
            ));
        }
    }

    PreflightVerdict {
        ready: reasons.is_empty(),
        reasons,
        warnings,
    }
}

/// One entry in a bot's incremental file manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub rel: String,
    pub size: u64,
    pub sha256: String,
    pub is_symlink: bool,
}

/// Strictly validate a manifest relative path: rejects symlinks, absolute paths,
/// `..` parent traversal, Windows drive prefixes, and null bytes.
/// On failure, returns a structured `PreflightIssue` naming the offending file's basename.
pub fn validate_manifest_entry(entry: &ManifestEntry) -> Result<(), PreflightIssue> {
    let fail = || {
        let basename = Path::new(&entry.rel)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();
        PreflightIssue::new(
            PreflightReasonCode::ManifestUnsafePath,
            None,
            vec![PreflightArg::text("file", basename)],
        )
    };
    if entry.is_symlink || entry.rel.is_empty() || entry.rel.contains('\0') || entry.rel.contains('\\') {
        return Err(fail());
    }
    let p = Path::new(&entry.rel);
    if p.is_absolute() {
        return Err(fail());
    }
    for c in p.components() {
        match c {
            Component::Normal(_) => {}
            _ => return Err(fail()),
        }
    }
    Ok(())
}

/// Compute the next hash in the incremental journal chain: `SHA-256(prev_hash || "\n" || line)`.
pub fn chain_hash(prev_hash: &str, line: &str) -> String {
    let mut h = Sha256::new();
    h.update(prev_hash.as_bytes());
    h.update(b"\n");
    h.update(line.as_bytes());
    hex::encode(h.finalize())
}

/// Incremental `jl` delta frame sent from home -> warm standby.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalDelta {
    pub bid: String,
    pub from_seq: u64,
    pub prev_hash: String,
    pub lines: Vec<String>,
    pub end_seq: u64,
    pub end_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedHead {
    pub seq: u64,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageError {
    InvalidBid,
    GapOrMismatch { expected_seq: u64, got_seq: u64 },
    ChainHashMismatch,
    /// `journal.jsonl` has fewer lines than `head.json` claims (corruption — fail closed).
    JournalShorterThanHead { head_seq: u64, journal_lines: u64 },
    Io(String),
}

/// Stages incremental `jl` frames into `<home>/bots-staged/<bid>/` (outside `events.jsonl`)
/// with hash-chain verification, crash-tail reconciliation on open, and Windows-safe atomic
/// `head.json` replacement (`crate::plat::fs::rename`).
pub struct WarmStager {
    root: PathBuf,
    head: StagedHead,
}

impl WarmStager {
    pub fn open(home: &Path, bid: &str) -> Result<Self, StageError> {
        if bid.is_empty()
            || !bid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(StageError::InvalidBid);
        }
        let root = home.join("bots-staged").join(bid);
        fs::create_dir_all(&root).map_err(|e| StageError::Io(e.to_string()))?;
        let head_path = root.join("head.json");
        let head = if head_path.exists() {
            let raw = fs::read_to_string(&head_path).map_err(|e| StageError::Io(e.to_string()))?;
            serde_json::from_str(&raw).unwrap_or(StagedHead {
                seq: 0,
                hash: String::new(),
            })
        } else {
            StagedHead {
                seq: 0,
                hash: String::new(),
            }
        };

        // Crash recovery reconciliation: if a crash happened after appending to `journal.jsonl`
        // but before `head.json` was atomically renamed, truncate any uncommitted tail beyond
        // `head.seq` so a retried delta NEVER appends duplicate lines. Fail closed if shorter!
        let journal_path = root.join("journal.jsonl");
        if journal_path.exists() {
            let f = File::open(&journal_path).map_err(|e| StageError::Io(e.to_string()))?;
            let lines: Vec<String> = BufReader::new(f)
                .lines()
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| StageError::Io(e.to_string()))?;
            let count = lines.len() as u64;
            if count < head.seq {
                return Err(StageError::JournalShorterThanHead {
                    head_seq: head.seq,
                    journal_lines: count,
                });
            }
            if count > head.seq {
                let tmp = root.join("journal.jsonl.reconcile");
                let mut tf = File::create(&tmp).map_err(|e| StageError::Io(e.to_string()))?;
                for l in lines.into_iter().take(head.seq as usize) {
                    tf.write_all(l.as_bytes())
                        .map_err(|e| StageError::Io(e.to_string()))?;
                    tf.write_all(b"\n")
                        .map_err(|e| StageError::Io(e.to_string()))?;
                }
                tf.sync_data().map_err(|e| StageError::Io(e.to_string()))?;
                drop(tf);
                crate::plat::fs::rename(&tmp, &journal_path)
                    .map_err(|e| StageError::Io(e.to_string()))?;
            }
        } else if head.seq > 0 {
            return Err(StageError::JournalShorterThanHead {
                head_seq: head.seq,
                journal_lines: 0,
            });
        }

        Ok(Self { root, head })
    }

    pub fn head(&self) -> &StagedHead {
        &self.head
    }

    /// Apply an incremental `JournalDelta`, verifying contiguous `from_seq`, `prev_hash`,
    /// and `end_hash`, fsyncing `journal.jsonl` and atomically replacing `head.json` via
    /// `crate::plat::fs::rename`.
    pub fn apply_delta(&mut self, delta: &JournalDelta) -> Result<StagedHead, StageError> {
        if delta.from_seq != self.head.seq {
            return Err(StageError::GapOrMismatch {
                expected_seq: self.head.seq,
                got_seq: delta.from_seq,
            });
        }
        if delta.prev_hash != self.head.hash {
            return Err(StageError::ChainHashMismatch);
        }
        let mut h = self.head.hash.clone();
        for line in &delta.lines {
            h = chain_hash(&h, line);
        }
        let expected_end_seq = self.head.seq + (delta.lines.len() as u64);
        if expected_end_seq != delta.end_seq || h != delta.end_hash {
            return Err(StageError::ChainHashMismatch);
        }

        let journal_path = self.root.join("journal.jsonl");
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&journal_path)
            .map_err(|e| StageError::Io(e.to_string()))?;
        for line in &delta.lines {
            f.write_all(line.as_bytes())
                .map_err(|e| StageError::Io(e.to_string()))?;
            f.write_all(b"\n")
                .map_err(|e| StageError::Io(e.to_string()))?;
        }
        f.flush().map_err(|e| StageError::Io(e.to_string()))?;
        f.sync_data().map_err(|e| StageError::Io(e.to_string()))?;

        let new_head = StagedHead {
            seq: delta.end_seq,
            hash: delta.end_hash.clone(),
        };
        let head_tmp = self.root.join("head.json.tmp");
        let head_path = self.root.join("head.json");
        let mut hf = File::create(&head_tmp).map_err(|e| StageError::Io(e.to_string()))?;
        let bytes = serde_json::to_vec(&new_head).map_err(|e| StageError::Io(e.to_string()))?;
        hf.write_all(&bytes)
            .map_err(|e| StageError::Io(e.to_string()))?;
        hf.sync_data().map_err(|e| StageError::Io(e.to_string()))?;
        drop(hf);
        crate::plat::fs::rename(&head_tmp, &head_path)
            .map_err(|e| StageError::Io(e.to_string()))?;

        self.head = new_head.clone();
        Ok(new_head)
    }

    pub fn staged_lines(&self) -> Result<Vec<String>, StageError> {
        let p = self.root.join("journal.jsonl");
        if !p.exists() {
            return Ok(vec![]);
        }
        let f = File::open(&p).map_err(|e| StageError::Io(e.to_string()))?;
        BufReader::new(f)
            .lines()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| StageError::Io(e.to_string()))
    }
}

/// Warm move phases (steps 1–9 of the winning blueprint; manual cooperative handoff only,
/// preserving §9.7's no-takeover safe default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovePhase {
    Idle,
    Preflight,
    PreCopy,
    Quiescing,
    FinalDelta,
    CustodyTransfer,
    Offered,
    Claimed,
    Completed,
    Cancelled,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_allows_different_builds_when_log_and_proto_compatible() {
        let needs = PreflightNeeds {
            bid: "B01MOVE".into(),
            source_log_level: 11,
            source_proto_min: 3,
            source_proto_max: 4,
            required_disk_mb: 500,
            required_providers: vec!["claude".into()],
        };
        let target = TargetCapabilities {
            mid: "mid-mac".into(),
            name: "Lab Mac".into(),
            online: true,
            on_probation: false,
            log_read_max: 12,
            proto_min: 3,
            proto_max: 5,
            free_disk_mb: 2048,
            signed_in_providers: vec!["claude".into()],
            move_in_progress: false,
        };
        let v = preflight_check(&needs, &target);
        assert!(v.ready);
        assert!(v.reasons.is_empty());
        assert!(v.warnings.is_empty());
    }

    #[test]
    fn preflight_blocks_probation_old_log_and_disk_full_with_typed_args_and_post_move_code() {
        let needs = PreflightNeeds {
            bid: "B01MOVE".into(),
            source_log_level: 12,
            source_proto_min: 3,
            source_proto_max: 4,
            required_disk_mb: 500,
            required_providers: vec!["claude".into()],
        };
        let target = TargetCapabilities {
            mid: "mid-mac".into(),
            name: "Lab Mac".into(),
            online: true,
            on_probation: true,
            log_read_max: 11,
            proto_min: 3,
            proto_max: 4,
            free_disk_mb: 100,
            signed_in_providers: vec![],
            move_in_progress: false,
        };
        let v = preflight_check(&needs, &target);
        assert!(!v.ready);
        let codes: Vec<&str> = v.reasons.iter().map(|r| r.reason_code.as_str()).collect();
        assert!(codes.contains(&"presence.move.failed.target_probation"));
        assert!(codes.contains(&"presence.move.failed.log_too_old"));
        assert!(codes.contains(&"presence.move.failed.disk_full"));

        // Verify typed "bytes" arg on disk_full.
        let disk = v
            .reasons
            .iter()
            .find(|r| r.reason_code == "presence.move.failed.disk_full")
            .unwrap();
        assert!(disk.args.iter().any(|a| a.name == "needed" && a.as_kind.as_deref() == Some("bytes")));

        // Verify post_move_reason_code on provider_missing warning.
        assert_eq!(v.warnings.len(), 1);
        assert_eq!(v.warnings[0].reason_code, "presence.move.failed.provider_missing");
        assert_eq!(
            v.warnings[0].post_move_reason_code.as_deref(),
            Some(POST_MOVE_PROVIDER_MISSING)
        );
    }

    #[test]
    fn manifest_rejects_symlinks_and_path_traversal_naming_basename() {
        assert!(validate_manifest_entry(&ManifestEntry {
            rel: "notes/memory.md".into(),
            size: 10,
            sha256: "abc".into(),
            is_symlink: false,
        })
        .is_ok());

        let err = validate_manifest_entry(&ManifestEntry {
            rel: "../secrets/vault.json".into(),
            size: 10,
            sha256: "abc".into(),
            is_symlink: false,
        })
        .unwrap_err();
        assert_eq!(err.reason_code, "presence.move.failed.unsafe_path");
        assert!(err.args.iter().any(|a| a.name == "file" && a.value == "vault.json"));

        let err2 = validate_manifest_entry(&ManifestEntry {
            rel: "dir/link.txt".into(),
            size: 10,
            sha256: "abc".into(),
            is_symlink: true,
        })
        .unwrap_err();
        assert_eq!(err2.reason_code, "presence.move.failed.unsafe_path");
        assert!(err2.args.iter().any(|a| a.name == "file" && a.value == "link.txt"));
    }

    #[test]
    fn warm_stager_recovers_crash_between_journal_append_and_head_rename() {
        let dir = crate::plat::tmp::dir("botmove-crash");

        let l1 = r#"{"$":"ThreadMsg","n":1}"#.to_string();
        let l2 = r#"{"$":"RecallNoted","n":2}"#.to_string();
        let h1 = chain_hash("", &l1);
        let h2 = chain_hash(&h1, &l2);

        {
            let mut stager = WarmStager::open(&dir, "B01CRASH").unwrap();
            stager
                .apply_delta(&JournalDelta {
                    bid: "B01CRASH".into(),
                    from_seq: 0,
                    prev_hash: String::new(),
                    lines: vec![l1.clone()],
                    end_seq: 1,
                    end_hash: h1.clone(),
                })
                .unwrap();

            // Simulate crash AFTER appending l2 to journal.jsonl but BEFORE updating head.json!
            let jp = dir.join("bots-staged").join("B01CRASH").join("journal.jsonl");
            let mut f = OpenOptions::new().append(true).open(&jp).unwrap();
            writeln!(f, "{l2}").unwrap();
            f.sync_data().unwrap();
        }

        // Reopen MUST reconcile/truncate uncommitted l2 back to head.seq=1,
        // so retrying delta (1 -> 2) produces exactly [l1, l2] with ZERO duplicates!
        let mut recovered = WarmStager::open(&dir, "B01CRASH").unwrap();
        assert_eq!(recovered.head().seq, 1);
        assert_eq!(recovered.staged_lines().unwrap(), vec![l1.clone()]);

        let h_final = recovered
            .apply_delta(&JournalDelta {
                bid: "B01CRASH".into(),
                from_seq: 1,
                prev_hash: h1,
                lines: vec![l2.clone()],
                end_seq: 2,
                end_hash: h2,
            })
            .unwrap();
        assert_eq!(h_final.seq, 2);
        assert_eq!(recovered.staged_lines().unwrap(), vec![l1, l2]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn all_preflight_reason_codes_share_presence_namespace() {
        for code in ALL_PREFLIGHT_REASON_CODES {
            assert!(code.starts_with("presence.move.failed."), "bad code: {code}");
        }
    }
}
