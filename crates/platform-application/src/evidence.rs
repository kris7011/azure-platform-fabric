use std::future::Future;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    access::PrincipalId,
    execution::queries::PageSize,
    planning::{PlanError, sha256},
};

pub const SCHEMA: &str = "platform.fabric/evidence/v1";
pub const EXPORT_SCHEMA: &str = "platform.fabric/evidence-export/v1";

/// Where a record came from. No local operation can produce `ProviderObserved`: a kind determines
/// its class and the database rejects the value until a provider adapter and migration exist.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SourceClass {
    LocalObserved,
    OfflineEvaluation,
    SyntheticFixture,
    ProviderObserved,
}

impl SourceClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalObserved => "local_observed",
            Self::OfflineEvaluation => "offline_evaluation",
            Self::SyntheticFixture => "synthetic_fixture",
            Self::ProviderObserved => "provider_observed",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    WorkloadEvent,
    ExecutionReceipt,
    InfrastructurePlan,
    ApprovalIssued,
    ApprovalConsumed,
    PolicyBundleActivated,
    PolicyEvaluation,
    ExceptionRequested,
    ExceptionReviewed,
    ExceptionRevoked,
    CostDatasetImported,
    CostAllocationRun,
    CostAllocation,
    BudgetEvaluation,
    BackupVerification,
    RestoreVerification,
    RecoveryDrill,
}

impl EvidenceKind {
    pub const ALL: [Self; 17] = [
        Self::WorkloadEvent,
        Self::ExecutionReceipt,
        Self::InfrastructurePlan,
        Self::ApprovalIssued,
        Self::ApprovalConsumed,
        Self::PolicyBundleActivated,
        Self::PolicyEvaluation,
        Self::ExceptionRequested,
        Self::ExceptionReviewed,
        Self::ExceptionRevoked,
        Self::CostDatasetImported,
        Self::CostAllocationRun,
        Self::CostAllocation,
        Self::BudgetEvaluation,
        Self::BackupVerification,
        Self::RestoreVerification,
        Self::RecoveryDrill,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkloadEvent => "workload_event",
            Self::ExecutionReceipt => "execution_receipt",
            Self::InfrastructurePlan => "infrastructure_plan",
            Self::ApprovalIssued => "approval_issued",
            Self::ApprovalConsumed => "approval_consumed",
            Self::PolicyBundleActivated => "policy_bundle_activated",
            Self::PolicyEvaluation => "policy_evaluation",
            Self::ExceptionRequested => "exception_requested",
            Self::ExceptionReviewed => "exception_reviewed",
            Self::ExceptionRevoked => "exception_revoked",
            Self::CostDatasetImported => "cost_dataset_imported",
            Self::CostAllocationRun => "cost_allocation_run",
            Self::CostAllocation => "cost_allocation",
            Self::BudgetEvaluation => "budget_evaluation",
            Self::BackupVerification => "backup_verification",
            Self::RestoreVerification => "restore_verification",
            Self::RecoveryDrill => "recovery_drill",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    pub fn source_class(self) -> SourceClass {
        match self {
            Self::PolicyEvaluation => SourceClass::OfflineEvaluation,
            Self::CostDatasetImported
            | Self::CostAllocationRun
            | Self::CostAllocation
            | Self::BudgetEvaluation => SourceClass::SyntheticFixture,
            Self::WorkloadEvent
            | Self::ExecutionReceipt
            | Self::InfrastructurePlan
            | Self::ApprovalIssued
            | Self::ApprovalConsumed
            | Self::PolicyBundleActivated
            | Self::ExceptionRequested
            | Self::ExceptionReviewed
            | Self::ExceptionRevoked
            | Self::BackupVerification
            | Self::RestoreVerification
            | Self::RecoveryDrill => SourceClass::LocalObserved,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum EvidenceError {
    #[error("the evidence record does not match its digests")]
    Digest,
    #[error("evidence content could not be encoded")]
    Encoding,
}

/// The fields that identify a source record. The evidence ID depends only on kind and source ID.
#[derive(Clone, Debug)]
pub struct EvidenceSource {
    pub kind: EvidenceKind,
    pub source_id: String,
    pub workload: Option<String>,
    pub team: Option<String>,
    pub stream_version: Option<i64>,
    pub actor: Option<PrincipalId>,
    pub occurred_at_ms: i64,
    pub correlation_id: Option<Uuid>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub schema: String,
    pub evidence_id: String,
    pub kind: EvidenceKind,
    pub source_id: String,
    pub source_class: SourceClass,
    pub workload: Option<String>,
    pub team: Option<String>,
    pub stream_version: Option<i64>,
    pub actor: Option<PrincipalId>,
    pub occurred_at_ms: i64,
    pub correlation_id: Option<Uuid>,
    /// Exact compact JSON. Hash these bytes to reproduce `content_digest`.
    pub content: String,
    pub content_digest: String,
    pub record_digest: String,
}

fn hash(value: &impl Serialize) -> Result<String, EvidenceError> {
    serde_json::to_vec(value)
        .map(|bytes| sha256(&bytes))
        .map_err(|_| EvidenceError::Encoding)
}

impl Evidence {
    pub fn seal(source: EvidenceSource, content: &impl Serialize) -> Result<Self, EvidenceError> {
        let content = serde_json::to_string(content).map_err(|_| EvidenceError::Encoding)?;
        Self::restore(source, content)
    }

    /// Rebuilds the sealed record from stored columns. Compare its digests with the stored ones.
    pub fn restore(source: EvidenceSource, content: String) -> Result<Self, EvidenceError> {
        let mut record = Self {
            schema: SCHEMA.into(),
            evidence_id: hash(&(SCHEMA, source.kind, &source.source_id))?,
            kind: source.kind,
            source_id: source.source_id,
            source_class: source.kind.source_class(),
            workload: source.workload,
            team: source.team,
            stream_version: source.stream_version,
            actor: source.actor,
            occurred_at_ms: source.occurred_at_ms,
            correlation_id: source.correlation_id,
            content_digest: sha256(content.as_bytes()),
            content,
            record_digest: String::new(),
        };
        record.record_digest = record.envelope_digest()?;
        Ok(record)
    }

    fn envelope_digest(&self) -> Result<String, EvidenceError> {
        hash(&(
            &self.schema,
            &self.evidence_id,
            self.kind,
            &self.source_id,
            self.source_class,
            &self.workload,
            &self.team,
            self.stream_version,
            self.actor,
            self.occurred_at_ms,
            self.correlation_id,
            &self.content_digest,
        ))
    }

    pub fn verify(&self) -> Result<(), EvidenceError> {
        let valid = self.schema == SCHEMA
            && self.source_class == self.kind.source_class()
            && self.evidence_id == hash(&(SCHEMA, self.kind, &self.source_id))?
            && self.content_digest == sha256(self.content.as_bytes())
            && self.record_digest == self.envelope_digest()?;
        if valid {
            Ok(())
        } else {
            Err(EvidenceError::Digest)
        }
    }
}

#[derive(Serialize)]
pub struct EvidenceEntry {
    pub sequence: i64,
    pub evidence: Evidence,
}

#[derive(Serialize)]
struct ExportHeader<'a> {
    schema: &'a str,
    workload: Option<&'a str>,
    through_sequence: i64,
}

#[derive(Serialize)]
struct ExportTrailer<'a> {
    entries: usize,
    export_digest: &'a str,
}

/// JSON Lines: a header, one line per record in sequence order and a trailer whose digest covers
/// every preceding byte. The same registry cut always produces the same bytes.
pub fn export(
    workload: Option<&str>,
    through_sequence: i64,
    entries: &[EvidenceEntry],
) -> Result<String, EvidenceError> {
    let line = |value: serde_json::Result<String>| value.map_err(|_| EvidenceError::Encoding);
    let mut document = line(serde_json::to_string(&ExportHeader {
        schema: EXPORT_SCHEMA,
        workload,
        through_sequence,
    }))?;
    document.push('\n');
    for entry in entries {
        entry.evidence.verify()?;
        document.push_str(&line(serde_json::to_string(entry))?);
        document.push('\n');
    }
    let trailer = line(serde_json::to_string(&ExportTrailer {
        entries: entries.len(),
        export_digest: &sha256(document.as_bytes()),
    }))?;
    document.push_str(&trailer);
    document.push('\n');
    Ok(document)
}

/// Restricts evidence reads to one workload and the caller's teams, or to everything for auditors.
pub enum EvidenceScope<'a> {
    Workload { name: &'a str, teams: Vec<String> },
    All,
}

pub trait EvidenceReader: Send + Sync {
    fn evidence(
        &self,
        scope: EvidenceScope<'_>,
        after: i64,
        size: PageSize,
    ) -> impl Future<Output = Result<Vec<EvidenceEntry>, PlanError>> + Send;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn record(content: serde_json::Value) -> Evidence {
        let source = EvidenceSource {
            kind: EvidenceKind::PolicyEvaluation,
            source_id: "evaluation-1".into(),
            workload: Some("ledger".into()),
            team: Some("ledger-team".into()),
            stream_version: Some(1),
            actor: None,
            occurred_at_ms: 1_000,
            correlation_id: None,
        };
        Evidence::seal(source, &content).unwrap()
    }

    #[test]
    fn identity_is_stable_and_every_field_is_covered_by_a_digest() {
        let first = record(json!({"decision": "allowed"}));
        assert_eq!(first, record(json!({"decision": "allowed"})));
        let changed = record(json!({"decision": "blocked"}));
        assert_eq!(first.evidence_id, changed.evidence_id);
        assert_ne!(first.content_digest, changed.content_digest);
        first.verify().unwrap();

        type Tamper = fn(&mut Evidence);
        let tampering: [Tamper; 7] = [
            |record| record.content.push(' '),
            |record| record.workload = Some("other".into()),
            |record| record.team = None,
            |record| record.occurred_at_ms += 1,
            |record| record.correlation_id = Some(Uuid::nil()),
            |record| record.source_class = SourceClass::ProviderObserved,
            |record| record.kind = EvidenceKind::ApprovalConsumed,
        ];
        for tamper in tampering {
            let mut modified = first.clone();
            tamper(&mut modified);
            assert_eq!(modified.verify(), Err(EvidenceError::Digest));
        }
    }

    #[test]
    fn no_evidence_kind_claims_provider_provenance() {
        for kind in EvidenceKind::ALL {
            assert_ne!(kind.source_class(), SourceClass::ProviderObserved);
            assert_eq!(EvidenceKind::parse(kind.as_str()), Some(kind));
            assert_eq!(json!(kind), kind.as_str());
        }
        assert_eq!(EvidenceKind::parse("provider_policy_state"), None);
        assert_eq!(
            json!(SourceClass::ProviderObserved),
            SourceClass::ProviderObserved.as_str()
        );
    }

    #[test]
    fn exports_are_reproducible_and_reject_modified_records() {
        let entry = |evidence| EvidenceEntry {
            sequence: 7,
            evidence,
        };
        let sealed = record(json!({"decision": "allowed"}));
        let first = export(Some("ledger"), 7, &[entry(sealed.clone())]).unwrap();
        assert_eq!(
            first,
            export(Some("ledger"), 7, &[entry(sealed.clone())]).unwrap()
        );
        let (body, trailer) = first.trim_end().rsplit_once('\n').unwrap();
        let trailer: serde_json::Value = serde_json::from_str(trailer).unwrap();
        assert_eq!(trailer["entries"], 1);
        assert_eq!(
            trailer["export_digest"],
            sha256(format!("{body}\n").as_bytes())
        );
        let mut modified = sealed;
        modified.content = "{}".into();
        assert!(export(Some("ledger"), 7, &[entry(modified)]).is_err());
    }
}
