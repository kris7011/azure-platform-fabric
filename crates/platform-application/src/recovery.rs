//! Versioned contracts for integrity verification and recovery exercises. A report describes what one
//! local run observed. It is neither a guarantee nor an objective.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    evidence::{Evidence, EvidenceError, EvidenceKind, EvidenceSource},
    planning::sha256,
};

pub const INTEGRITY_SCHEMA: &str = "platform.fabric/integrity-report/v1";
pub const RECOVERY_SCHEMA: &str = "platform.fabric/recovery-report/v1";
pub const MAX_REPORT_BYTES: u64 = 12 * 1024;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub records: i64,
    pub violations: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LastEvent {
    pub event_id: Uuid,
    pub occurred_at_ms: i64,
}

/// What a full read of one database snapshot established.
#[derive(Clone, Debug, Serialize)]
pub struct IntegrityReport {
    pub schema: &'static str,
    pub checks: BTreeMap<&'static str, Check>,
    /// Digest of the projection replayed from history, and of the stored one.
    pub replayed_projection_digest: String,
    pub stored_projection_digest: String,
    pub events: i64,
    pub last_event: Option<LastEvent>,
    pub verified: bool,
}

impl IntegrityReport {
    pub fn new(
        checks: BTreeMap<&'static str, Check>,
        replayed: &str,
        stored: &str,
        last_event: Option<LastEvent>,
    ) -> Self {
        let events = checks
            .get("workload_events")
            .map_or(0, |check| check.records);
        let (replayed, stored) = (sha256(replayed.as_bytes()), sha256(stored.as_bytes()));
        let verified = replayed == stored && checks.values().all(|check| check.violations == 0);
        Self {
            schema: INTEGRITY_SCHEMA,
            checks,
            replayed_projection_digest: replayed,
            stored_projection_digest: stored,
            events,
            last_event,
            verified,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryKind {
    BackupVerification,
    RestoreVerification,
    RecoveryDrill,
}

impl RecoveryKind {
    fn evidence(self) -> EvidenceKind {
        match self {
            Self::BackupVerification => EvidenceKind::BackupVerification,
            Self::RestoreVerification => EvidenceKind::RestoreVerification,
            Self::RecoveryDrill => EvidenceKind::RecoveryDrill,
        }
    }
}

/// Identifies a database without its credentials or address.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DatabaseIdentity {
    pub system_identifier: String,
    pub database: String,
}

impl DatabaseIdentity {
    fn valid(&self) -> bool {
        let name = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
        (1..=20).contains(&self.system_identifier.len())
            && self
                .system_identifier
                .bytes()
                .all(|byte| byte.is_ascii_digit())
            && (1..=63).contains(&self.database.len())
            && self.database.bytes().all(name)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BackupFacts {
    pub sha256: String,
    pub bytes: u64,
    /// When the snapshot that the backup contains was taken.
    pub consistency_point_ms: i64,
    pub events: i64,
    pub last_event: Option<LastEvent>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RestoreFacts {
    pub target: DatabaseIdentity,
    pub started_at_ms: i64,
    pub restored_at_ms: i64,
    pub verified_at_ms: i64,
    /// When a service answered readiness against the restored database, if one was started.
    pub ready_at_ms: Option<i64>,
    pub tables_compared: u32,
    pub projection_rebuild_matched: bool,
}

/// What the restored database lacked compared with the source at the simulated incident.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DataLossFacts {
    pub incident_at_ms: i64,
    pub source_events: i64,
    pub lost_events: i64,
    /// From the backup consistency point to the last source event that the restore lacked. `None`
    /// when no write followed the backup, which says nothing about the recovery point.
    pub lost_interval_ms: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RecoveryReport {
    pub schema: String,
    pub report_id: Uuid,
    pub kind: RecoveryKind,
    pub source: DatabaseIdentity,
    pub backup: BackupFacts,
    pub restore: Option<RestoreFacts>,
    pub data_loss: Option<DataLossFacts>,
    pub completed_at_ms: i64,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RecoveryError {
    #[error("invalid recovery report: {0}")]
    Report(&'static str),
    #[error(transparent)]
    Evidence(#[from] EvidenceError),
}

impl RecoveryReport {
    pub fn parse(bytes: &[u8]) -> Result<Self, RecoveryError> {
        let report: Self = serde_json::from_slice(bytes)
            .map_err(|_| RecoveryError::Report("expected the v1 schema"))?;
        report.validate().map_err(RecoveryError::Report)?;
        Ok(report)
    }

    /// Refuses claims that contradict each other, such as a drill without a measured restore.
    fn validate(&self) -> Result<(), &'static str> {
        let require = |condition: bool, reason| if condition { Ok(()) } else { Err(reason) };
        let digest = &self.backup.sha256;
        require(self.schema == RECOVERY_SCHEMA, "unsupported schema")?;
        require(!self.report_id.is_nil(), "nil report ID")?;
        require(self.source.valid(), "invalid source identity")?;
        require(
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "invalid backup digest",
        )?;
        let backup = &self.backup;
        require(
            backup.bytes > 0 && backup.consistency_point_ms > 0 && backup.events >= 0,
            "invalid backup facts",
        )?;
        require(
            (backup.events > 0) == backup.last_event.is_some(),
            "event count and last event disagree",
        )?;
        let expected = match self.kind {
            RecoveryKind::BackupVerification => (false, false),
            RecoveryKind::RestoreVerification => (true, false),
            RecoveryKind::RecoveryDrill => (true, true),
        };
        require(
            (self.restore.is_some(), self.data_loss.is_some()) == expected,
            "facts do not match the report kind",
        )?;
        let mut latest = backup.consistency_point_ms;
        if let Some(restore) = &self.restore {
            require(restore.target.valid(), "invalid target identity")?;
            require(
                restore.target != self.source,
                "a restore target cannot be its source",
            )?;
            require(
                latest <= restore.started_at_ms
                    && restore.started_at_ms <= restore.restored_at_ms
                    && restore.restored_at_ms <= restore.verified_at_ms,
                "restore times are out of order",
            )?;
            require(
                restore.tables_compared > 0 && restore.projection_rebuild_matched,
                "the restore was not verified",
            )?;
            latest = restore.verified_at_ms;
            if let Some(ready) = restore.ready_at_ms {
                require(
                    ready >= restore.restored_at_ms,
                    "restore times are out of order",
                )?;
                latest = latest.max(ready);
            }
        }
        if let Some(loss) = &self.data_loss {
            require(
                loss.incident_at_ms >= backup.consistency_point_ms
                    && loss.lost_events == loss.source_events - backup.events
                    && loss.lost_events >= 0,
                "data loss facts are inconsistent",
            )?;
            // Without a later write there is no observed recovery point, and zero would be a claim.
            require(
                (loss.lost_events > 0) == loss.lost_interval_ms.is_some()
                    && loss.lost_interval_ms.is_none_or(|interval| interval >= 0),
                "a recovery point needs a post-backup write",
            )?;
        }
        require(
            self.completed_at_ms >= latest,
            "report times are out of order",
        )
    }

    /// Seals the report as a local observation. Its ID makes recording idempotent.
    pub fn evidence(&self, correlation_id: Uuid) -> Result<Evidence, RecoveryError> {
        let source = EvidenceSource {
            kind: self.kind.evidence(),
            source_id: self.report_id.to_string(),
            workload: None,
            team: None,
            stream_version: None,
            actor: None,
            occurred_at_ms: self.completed_at_ms,
            correlation_id: Some(correlation_id),
        };
        Ok(Evidence::seal(source, self)?)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::evidence::SourceClass;

    fn drill() -> Value {
        json!({
            "schema": RECOVERY_SCHEMA, "report_id": Uuid::from_u128(7), "kind": "recovery_drill",
            "source": {"system_identifier": "7300000000000000001", "database": "fabric"},
            "backup": {"sha256": "ab".repeat(32), "bytes": 4096, "consistency_point_ms": 1_000, "events": 3,
                "last_event": {"event_id": Uuid::from_u128(1), "occurred_at_ms": 900}},
            "restore": {"target": {"system_identifier": "7300000000000000002", "database": "fabric_restore_0a1b"},
                "started_at_ms": 2_000, "restored_at_ms": 3_000, "verified_at_ms": 4_000, "ready_at_ms": 4_500,
                "tables_compared": 27, "projection_rebuild_matched": true},
            "data_loss": {"incident_at_ms": 1_900, "source_events": 4, "lost_events": 1, "lost_interval_ms": 700},
            "completed_at_ms": 5_000,
        })
    }

    fn parse(value: &Value) -> Result<RecoveryReport, RecoveryError> {
        RecoveryReport::parse(value.to_string().as_bytes())
    }

    #[test]
    fn a_complete_drill_becomes_locally_observed_evidence() {
        let report = parse(&drill()).unwrap();
        let evidence = report.evidence(Uuid::from_u128(9)).unwrap();
        evidence.verify().unwrap();
        assert_eq!(evidence.kind, EvidenceKind::RecoveryDrill);
        assert_eq!(evidence.source_class, SourceClass::LocalObserved);
        assert_eq!(evidence.source_id, report.report_id.to_string());
        let stored: RecoveryReport = serde_json::from_str(&evidence.content).unwrap();
        assert_eq!(stored, report);
        assert!(drill().to_string().len() < MAX_REPORT_BYTES as usize);
    }

    #[test]
    fn each_kind_requires_exactly_its_own_facts() {
        for (kind, restore, loss) in [
            ("backup_verification", false, false),
            ("restore_verification", true, false),
            ("recovery_drill", true, true),
        ] {
            for (keep_restore, keep_loss) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let mut report = drill();
                report["kind"] = kind.into();
                if !keep_restore {
                    report["restore"] = Value::Null;
                }
                if !keep_loss {
                    report["data_loss"] = Value::Null;
                }
                assert_eq!(
                    parse(&report).is_ok(),
                    (keep_restore, keep_loss) == (restore, loss),
                    "{kind}"
                );
            }
        }
    }

    #[test]
    fn rejects_inconsistent_or_unverified_claims() {
        for (pointer, value) in [
            ("/schema", json!("platform.fabric/recovery-report/v2")),
            ("/report_id", json!(Uuid::nil())),
            ("/backup/sha256", json!("AB".repeat(32))),
            ("/backup/bytes", json!(0)),
            ("/backup/last_event", Value::Null),
            ("/source/system_identifier", json!("host=db password=x")),
            (
                "/restore/target",
                json!({"system_identifier": "7300000000000000001", "database": "fabric"}),
            ),
            ("/restore/restored_at_ms", json!(1_999)),
            ("/restore/verified_at_ms", json!(2_999)),
            ("/restore/ready_at_ms", json!(2_999)),
            ("/restore/tables_compared", json!(0)),
            ("/restore/projection_rebuild_matched", json!(false)),
            ("/data_loss/lost_events", json!(0)),
            ("/data_loss/lost_interval_ms", Value::Null),
            ("/data_loss/incident_at_ms", json!(999)),
            ("/completed_at_ms", json!(4_499)),
        ] {
            let mut report = drill();
            *report.pointer_mut(pointer).unwrap() = value;
            assert!(parse(&report).is_err(), "{pointer}");
        }
        let mut report = drill();
        report["note"] = json!("free text");
        assert!(parse(&report).is_err());
    }

    #[test]
    fn a_drill_without_later_writes_reports_no_recovery_point() {
        let mut report = drill();
        report["data_loss"] = json!({"incident_at_ms": 1_900, "source_events": 3, "lost_events": 0,
            "lost_interval_ms": null});
        assert!(parse(&report).is_ok());
        report["data_loss"]["lost_interval_ms"] = json!(0);
        assert!(parse(&report).is_err());
    }

    #[test]
    fn any_violation_or_projection_difference_fails_verification() {
        let check = |violations| {
            BTreeMap::from([(
                "workload_events",
                Check {
                    records: 2,
                    violations,
                },
            )])
        };
        assert!(IntegrityReport::new(check(0), "a", "a", None).verified);
        assert!(!IntegrityReport::new(check(1), "a", "a", None).verified);
        assert!(!IntegrityReport::new(check(0), "a", "b", None).verified);
    }
}
