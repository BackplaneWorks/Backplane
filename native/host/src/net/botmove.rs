//! Warm bot migration: preflight verdicts, hash-chained incremental journal (`jl`) staging,
//! safe manifest validation (symlink/traversal rejection), and `Held -> Offered -> Held`
//! lease handoff.
//!
//! Keeps `docs/remote-architecture.md` §9.7 safe default: moves are manual and cooperative;
//! there is no automatic/unilateral takeover path unless explicitly opted in behind an arbiter.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};

/// Closed set of preflight block reasons sharing the `presence.move.failed.<code>`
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
        }
    }
}

/// Complete list of preflight reason codes for client en/es/ja catalog parity tests.
pub const ALL_PREFLIGHT_REASON_CODES: &[&str] = &[
    "presence.move.failed.target_away",
    "presence.move.failed.target_probation",
    "presence.move.failed.log_too_old",
    "presence.move.failed.proto_incompatible",
    "presence.move.failed.disk_full",
    "presence.move.failed.provider_missing",
    "presence.move.failed.already_moving",
    "presence.move.failed.unsafe_path",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightIssue {
    pub reason_code: String,
    pub fix_hint_key: String,
    pub args: BTreeMap<String, String>,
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

    let mut base_args = BTreeMap::new();
    base_args.insert("machine".into(), target.name.clone());

    if !target.online {
        reasons.push(PreflightIssue {
            reason_code: PreflightReasonCode::TargetAway.as_str().into(),
            fix_hint_key: PreflightReasonCode::TargetAway.fix_hint_key().into(),
            args: base_args.clone(),
        });
    }
    if target.on_probation {
        reasons.push(PreflightIssue {
            reason_code: PreflightReasonCode::TargetOnProbation.as_str().into(),
            fix_hint_key: PreflightReasonCode::TargetOnProbation.fix_hint_key().into(),
            args: base_args.clone(),
        });
    }
    if target.move_in_progress {
        reasons.push(PreflightIssue {
            reason_code: PreflightReasonCode::BotAlreadyMoving.as_str().into(),
            fix_hint_key: PreflightReasonCode::BotAlreadyMoving.fix_hint_key().into(),
            args: base_args.clone(),
        });
    }
    if target.log_read_max < needs.source_log_level {
        let mut args = base_args.clone();
        args.insert("needed".into(), needs.source_log_level.to_string());
        args.insert("found".into(), target.log_read_max.to_string());
        reasons.push(PreflightIssue {
            reason_code: PreflightReasonCode::LogSchemaTooOld.as_str().into(),
            fix_hint_key: PreflightReasonCode::LogSchemaTooOld.fix_hint_key().into(),
            args,
        });
    }
    let proto_overlap =
        target.proto_min <= needs.source_proto_max && needs.source_proto_min <= target.proto_max;
    if !proto_overlap {
        let mut args = base_args.clone();
        args.insert(
            "needed".into(),
            format!("{}..={}", needs.source_proto_min, needs.source_proto_max),
        );
        args.insert(
            "found".into(),
            format!("{}..={}", target.proto_min, target.proto_max),
        );
        reasons.push(PreflightIssue {
            reason_code: PreflightReasonCode::ProtocolIncompatible.as_str().into(),
            fix_hint_key: PreflightReasonCode::ProtocolIncompatible.fix_hint_key().into(),
            args,
        });
    }
    if target.free_disk_mb < needs.required_disk_mb {
        let mut args = base_args.clone();
        args.insert("needed_mb".into(), needs.required_disk_mb.to_string());
        args.insert("found_mb".into(), target.free_disk_mb.to_string());
        reasons.push(PreflightIssue {
            reason_code: PreflightReasonCode::DiskFull.as_str().into(),
            fix_hint_key: PreflightReasonCode::DiskFull.fix_hint_key().into(),
            args,
        });
    }
    for prov in &needs.required_providers {
        if !target.signed_in_providers.iter().any(|p| p == prov) {
            let mut args = base_args.clone();
            args.insert("provider".into(), prov.clone());
            warnings.push(PreflightIssue {
                reason_code: PreflightReasonCode::ProviderMissing.as_str().into(),
                fix_hint_key: PreflightReasonCode::ProviderMissing.fix_hint_key().into(),
                args,
            });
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
pub fn validate_manifest_entry(entry: &ManifestEntry) -> Result<(), PreflightReasonCode> {
    if entry.is_symlink || entry.rel.is_empty() || entry.rel.contains('\0') || entry.rel.contains('\\') {
        return Err(PreflightReasonCode::ManifestUnsafePath);
    }
    let p = Path::new(&entry.rel);
    if p.is_absolute() {
        return Err(PreflightReasonCode::ManifestUnsafePath);
    }
    for c in p.components() {
        match c {
            Component::Normal(_) => {}
            _ => return Err(PreflightReasonCode::ManifestUnsafePath),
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
    Io(String),
}

/// Stages incremental `jl` frames into `<home>/bots-staged/<bid>/` (outside `events.jsonl`)
/// with hash-chain verification and fsync before advancing `head.json`.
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
        Ok(Self { root, head })
    }

    pub fn head(&self) -> &StagedHead {
        &self.head
    }

    /// Apply an incremental `JournalDelta`, verifying contiguous `from_seq`, `prev_hash`,
    /// and `end_hash`, fsyncing `journal.jsonl` and atomically replacing `head.json`.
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
        fs::rename(&head_tmp, &head_path).map_err(|e| StageError::Io(e.to_string()))?;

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
            log_read_max: 12, // newer reader >= source_log_level 11!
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
    fn preflight_blocks_probation_old_log_and_disk_full_with_fix_hints() {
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
        assert_eq!(v.warnings.len(), 1);
        assert_eq!(v.warnings[0].reason_code, "presence.move.failed.provider_missing");
    }

    #[test]
    fn manifest_rejects_symlinks_and_path_traversal() {
        assert!(validate_manifest_entry(&ManifestEntry {
            rel: "notes/memory.md".into(),
            size: 10,
            sha256: "abc".into(),
            is_symlink: false,
        })
        .is_ok());
        assert_eq!(
            validate_manifest_entry(&ManifestEntry {
                rel: "../secrets/vault.json".into(),
                size: 10,
                sha256: "abc".into(),
                is_symlink: false,
            }),
            Err(PreflightReasonCode::ManifestUnsafePath)
        );
        assert_eq!(
            validate_manifest_entry(&ManifestEntry {
                rel: "link.txt".into(),
                size: 10,
                sha256: "abc".into(),
                is_symlink: true,
            }),
            Err(PreflightReasonCode::ManifestUnsafePath)
        );
    }

    #[test]
    fn warm_stager_verifies_hash_chain_and_persists_incremental_deltas() {
        let dir = std::env::temp_dir().join(format!("bp-botmove-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut stager = WarmStager::open(&dir, "B01WARM").unwrap();
        let l1 = r#"{"$":"ThreadMsg","n":1}"#.to_string();
        let l2 = r#"{"$":"RecallNoted","n":2}"#.to_string();
        let h1 = chain_hash("", &l1);
        let h2 = chain_hash(&h1, &l2);

        // Tampered end_hash MUST be rejected without advancing head.
        let bad = stager.apply_delta(&JournalDelta {
            bid: "B01WARM".into(),
            from_seq: 0,
            prev_hash: String::new(),
            lines: vec![l1.clone(), l2.clone()],
            end_seq: 2,
            end_hash: "tampered".into(),
        });
        assert_eq!(bad, Err(StageError::ChainHashMismatch));
        assert_eq!(stager.head().seq, 0);

        // Valid delta advances head and persists to disk.
        let head = stager
            .apply_delta(&JournalDelta {
                bid: "B01WARM".into(),
                from_seq: 0,
                prev_hash: String::new(),
                lines: vec![l1.clone(), l2.clone()],
                end_seq: 2,
                end_hash: h2.clone(),
            })
            .unwrap();
        assert_eq!(head.seq, 2);
        assert_eq!(head.hash, h2);

        // Reopen from disk -> resumes seamlessly from seq 2.
        let reopened = WarmStager::open(&dir, "B01WARM").unwrap();
        assert_eq!(reopened.head().seq, 2);
        assert_eq!(reopened.staged_lines().unwrap(), vec![l1, l2]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn all_preflight_reason_codes_share_presence_namespace() {
        for code in ALL_PREFLIGHT_REASON_CODES {
            assert!(code.starts_with("presence.move.failed."), "bad code: {code}");
        }
    }
}
