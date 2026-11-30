use std::collections::BTreeMap;

use platform_application::governance::GovernanceTransaction;
use platform_application::{
    access::PrincipalId,
    evidence::{
        Evidence, EvidenceEntry, EvidenceKind, EvidenceReader, EvidenceScope, EvidenceSource,
        SCHEMA,
    },
    execution::queries::PageSize,
    planning::{Approval, Plan, PlanError, PlanningStore, PlanningTransaction},
};
use platform_domain::Slug;
use serde_json::json;
use sqlx::{FromRow, PgConnection, types::Json};
use uuid::Uuid;

use super::{Postgres, events::EventRow, planning::ApprovalRow};

/// Writers share this lock until commit. An export takes it exclusively to find a stable cut, so a
/// slower transaction cannot later commit a lower sequence into an exported range.
const EVIDENCE_LOCK: &str = "SELECT pg_advisory_xact_lock_shared(742081304, 0)";
const EVIDENCE_CUT_LOCK: &str = "SELECT pg_advisory_xact_lock(742081304, 0)";
const EXPORT_BATCH: i64 = 256;

pub(super) enum RecordError {
    Conflict,
    Storage(sqlx::Error),
}

impl RecordError {
    pub(super) fn reason(&self) -> &'static str {
        match self {
            Self::Conflict => "conflict",
            Self::Storage(_) => "storage",
        }
    }
}

impl From<sqlx::Error> for RecordError {
    fn from(error: sqlx::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<RecordError> for PlanError {
    fn from(error: RecordError) -> Self {
        match error {
            RecordError::Conflict => Self::EvidenceIntegrity,
            RecordError::Storage(error) => Self::storage(error),
        }
    }
}

/// Repeating the same fact is harmless. A different fact under the same identity is an error.
pub(super) async fn insert_evidence(
    connection: &mut PgConnection,
    evidence: &Evidence,
) -> Result<(), RecordError> {
    sqlx::query(EVIDENCE_LOCK).execute(&mut *connection).await?;
    let inserted = sqlx::query(
        "INSERT INTO audit_evidence (evidence_id, schema_version, kind, source_id, source_class, workload,
             team, stream_version, actor_tenant, actor_object, occurred_at_ms, correlation_id, content,
             content_digest, record_digest)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
         ON CONFLICT (evidence_id) DO NOTHING",
    )
    .bind(&evidence.evidence_id)
    .bind(&evidence.schema)
    .bind(evidence.kind.as_str())
    .bind(&evidence.source_id)
    .bind(evidence.source_class.as_str())
    .bind(&evidence.workload)
    .bind(&evidence.team)
    .bind(evidence.stream_version)
    .bind(evidence.actor.map(|actor| actor.tenant_id))
    .bind(evidence.actor.map(|actor| actor.object_id))
    .bind(evidence.occurred_at_ms)
    .bind(evidence.correlation_id)
    .bind(&evidence.content)
    .bind(&evidence.content_digest)
    .bind(&evidence.record_digest)
    .execute(&mut *connection)
    .await?;
    if inserted.rows_affected() == 1 {
        return Ok(());
    }
    let same: Option<bool> =
        sqlx::query_scalar("SELECT content_digest = $2 FROM audit_evidence WHERE evidence_id = $1")
            .bind(&evidence.evidence_id)
            .bind(&evidence.content_digest)
            .fetch_optional(connection)
            .await?;
    if same == Some(true) {
        Ok(())
    } else {
        Err(RecordError::Conflict)
    }
}

/// Seals evidence for events, receipts, plans and approvals that have none yet. Records written by
/// earlier phases have no stored request correlation or, for events, no actor.
pub(super) async fn collect(
    connection: &mut PgConnection,
    workload: &Slug,
) -> Result<(), PlanError> {
    let name = workload.as_str();
    let mut sealed = Vec::new();
    let events = sqlx::query_as::<_, EventRow>(
        "SELECT * FROM workload_events e WHERE stream_id = $1 AND NOT EXISTS
             (SELECT 1 FROM audit_evidence a WHERE a.kind = 'workload_event' AND a.source_id = e.event_id::text)
         ORDER BY stream_version",
    )
    .bind(name)
    .fetch_all(&mut *connection)
    .await
    .map_err(PlanError::storage)?;
    for row in events {
        let record = row.decode().map_err(PlanError::storage)?;
        let source = EvidenceSource {
            kind: EvidenceKind::WorkloadEvent,
            source_id: record.event_id.to_string(),
            workload: Some(record.stream_id.to_string()),
            team: Some(record.event.owner().to_string()),
            stream_version: Some(record.stream_version),
            actor: None,
            occurred_at_ms: record.timestamp_unix_ms,
            correlation_id: Some(record.correlation_id),
        };
        let content = json!({
            "event_id": record.event_id, "command_id": record.command_id,
            "event_type": record.event.kind().as_str(), "owner": record.event.owner().as_str(),
            "environment": record.event.environment().map(|environment| environment.as_str()),
        });
        sealed.push(Evidence::seal(source, &content).map_err(PlanError::storage)?);
    }

    #[derive(FromRow)]
    struct Receipt {
        job_id: Uuid,
        source_event_id: Uuid,
        stream_version: i64,
        correlation_id: Uuid,
        disposition: String,
        owner: String,
        environment: String,
        recorded_at_ms: i64,
    }
    let receipts = sqlx::query_as::<_, Receipt>(
        "SELECT r.job_id, o.source_event_id, e.stream_version, e.correlation_id, r.disposition, r.owner,
                r.environment, floor(extract(epoch FROM r.recorded_at) * 1000)::bigint AS recorded_at_ms
         FROM execution_receipts r
         JOIN execution_outbox o ON o.message_id = r.job_id
         JOIN workload_events e ON e.event_id = o.source_event_id
         WHERE e.stream_id = $1 AND NOT EXISTS
             (SELECT 1 FROM audit_evidence a WHERE a.kind = 'execution_receipt' AND a.source_id = r.job_id::text)
         ORDER BY e.stream_version",
    )
    .bind(name)
    .fetch_all(&mut *connection)
    .await
    .map_err(PlanError::storage)?;
    for row in receipts {
        let source = EvidenceSource {
            kind: EvidenceKind::ExecutionReceipt,
            source_id: row.job_id.to_string(),
            workload: Some(name.to_owned()),
            team: Some(row.owner),
            stream_version: Some(row.stream_version),
            actor: None,
            occurred_at_ms: row.recorded_at_ms,
            correlation_id: Some(row.correlation_id),
        };
        let content = json!({
            "job_id": row.job_id, "source_event_id": row.source_event_id,
            "disposition": row.disposition, "environment": row.environment,
        });
        sealed.push(Evidence::seal(source, &content).map_err(PlanError::storage)?);
    }

    let plans: Vec<Json<Plan>> = sqlx::query_scalar(
        "SELECT p.record FROM azure_infrastructure_plans p JOIN workload_events e ON e.event_id = p.source_event_id
         WHERE e.stream_id = $1 ORDER BY (p.record->>'created_at_ms')::bigint, p.plan_id",
    )
    .bind(name)
    .fetch_all(&mut *connection)
    .await
    .map_err(PlanError::storage)?;
    let plan_source =
        |plan: &Plan, kind, source_id, actor: PrincipalId, occurred_at_ms| EvidenceSource {
            kind,
            source_id,
            workload: Some(plan.content.workload.clone()),
            team: Some(plan.content.owner.clone()),
            stream_version: Some(plan.content.stream_version),
            actor: Some(actor),
            occurred_at_ms,
            correlation_id: None,
        };
    let recorded: Vec<(String, String)> = sqlx::query_as(
        "SELECT kind, source_id FROM audit_evidence
         WHERE workload = $1 AND kind IN ('infrastructure_plan', 'approval_issued', 'approval_consumed')",
    )
    .bind(name)
    .fetch_all(&mut *connection)
    .await
    .map_err(PlanError::storage)?;
    let missing = |kind: EvidenceKind, id: &str| {
        !recorded
            .iter()
            .any(|(stored, source)| stored == kind.as_str() && source == id)
    };
    for Json(plan) in &plans {
        let kind = EvidenceKind::InfrastructurePlan;
        if missing(kind, &plan.id) {
            let source = plan_source(
                plan,
                kind,
                plan.id.clone(),
                plan.requested_by,
                plan.created_at_ms,
            );
            let evidence = Evidence::seal(source, &plan.evidence_content());
            sealed.push(evidence.map_err(PlanError::storage)?);
        }
        for approval in approvals(connection, &plan.id).await? {
            let (kind, id) = (EvidenceKind::ApprovalIssued, approval.id.to_string());
            if missing(kind, &id) {
                // Phase 4 did not store the issue time. The plan time is the earliest possible one.
                let actor = approval.approved_by;
                let source = plan_source(plan, kind, id.clone(), actor, plan.created_at_ms);
                let evidence = Evidence::seal(source, &approval.issue_evidence());
                sealed.push(evidence.map_err(PlanError::storage)?);
            }
            let kind = EvidenceKind::ApprovalConsumed;
            if let (Some(actor), Some(at)) = (approval.consumed_by, approval.consumed_at_ms)
                && missing(kind, &id)
            {
                let source = plan_source(plan, kind, id, actor, at);
                let evidence = Evidence::seal(source, &approval.consumption_evidence(actor, at));
                sealed.push(evidence.map_err(PlanError::storage)?);
            }
        }
    }
    for evidence in &sealed {
        insert_evidence(connection, evidence).await?;
    }
    Ok(())
}

async fn approvals(
    connection: &mut PgConnection,
    plan_id: &str,
) -> Result<Vec<Approval>, PlanError> {
    sqlx::query_as::<_, ApprovalRow>(
        "SELECT * FROM azure_approval_status WHERE plan_id = $1 ORDER BY approval_id",
    )
    .bind(plan_id)
    .fetch_all(connection)
    .await
    .map_err(PlanError::storage)?
    .into_iter()
    .map(ApprovalRow::decode)
    .collect()
}

#[derive(FromRow)]
pub(super) struct EvidenceRow {
    sequence: i64,
    evidence_id: String,
    schema_version: String,
    kind: String,
    source_id: String,
    source_class: String,
    workload: Option<String>,
    team: Option<String>,
    stream_version: Option<i64>,
    actor_tenant: Option<Uuid>,
    actor_object: Option<Uuid>,
    occurred_at_ms: i64,
    correlation_id: Option<Uuid>,
    content: String,
    content_digest: String,
    record_digest: String,
}

impl EvidenceRow {
    pub(super) fn sequence(&self) -> i64 {
        self.sequence
    }

    pub(super) fn decode(self) -> Result<EvidenceEntry, PlanError> {
        let kind = EvidenceKind::parse(&self.kind).ok_or(PlanError::EvidenceIntegrity)?;
        let actor = self.actor_tenant.zip(self.actor_object);
        let source = EvidenceSource {
            kind,
            source_id: self.source_id,
            workload: self.workload,
            team: self.team,
            stream_version: self.stream_version,
            actor: actor.map(|(tenant_id, object_id)| PrincipalId {
                tenant_id,
                object_id,
            }),
            occurred_at_ms: self.occurred_at_ms,
            correlation_id: self.correlation_id,
        };
        let evidence =
            Evidence::restore(source, self.content).map_err(|_| PlanError::EvidenceIntegrity)?;
        // A row changed outside the application no longer reproduces its stored digests.
        let intact = self.schema_version == SCHEMA
            && self.source_class == evidence.source_class.as_str()
            && self.evidence_id == evidence.evidence_id
            && self.content_digest == evidence.content_digest
            && self.record_digest == evidence.record_digest;
        if !intact {
            return Err(PlanError::EvidenceIntegrity);
        }
        Ok(EvidenceEntry {
            sequence: self.sequence,
            evidence,
        })
    }
}

impl EvidenceReader for Postgres {
    async fn evidence(
        &self,
        scope: EvidenceScope<'_>,
        after: i64,
        size: PageSize,
    ) -> Result<Vec<EvidenceEntry>, PlanError> {
        let (workload, teams) = match scope {
            EvidenceScope::Workload { name, teams } => (Some(name), Some(teams)),
            EvidenceScope::All => (None, None),
        };
        sqlx::query_as::<_, EvidenceRow>(
            "SELECT * FROM audit_evidence
             WHERE sequence > $1 AND ($2::text IS NULL OR workload = $2) AND ($3::text[] IS NULL OR team = ANY($3))
             ORDER BY sequence LIMIT $4",
        )
        .bind(after)
        .bind(workload)
        .bind(teams)
        .bind(size.with_lookahead())
        .fetch_all(&self.pool)
        .await
        .map_err(PlanError::storage)?
        .into_iter()
        .map(|row| row.decode().inspect_err(|_| self.metrics.evidence_failure("integrity")))
        .collect()
    }
}

impl Postgres {
    /// Collects missing evidence under each workload's stream lock, then reads a stable cut in
    /// batches. Local administration only. Pass an earlier cut to reproduce an earlier export.
    pub async fn export_evidence(
        &self,
        workload: Option<&Slug>,
        through: Option<i64>,
    ) -> Result<(i64, Vec<EvidenceEntry>), PlanError> {
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT stream_id::text FROM workload_events WHERE $1::text IS NULL OR stream_id = $1 ORDER BY 1",
        )
        .bind(workload.map(Slug::as_str))
        .fetch_all(&self.pool)
        .await
        .map_err(PlanError::storage)?;
        if through.is_none() {
            for name in names {
                let name = Slug::parse(name).map_err(PlanError::storage)?;
                let mut tx = self.begin_plan(&name).await?;
                tx.collect_evidence().await?;
                tx.commit().await?;
            }
        }
        let cut = self.evidence_cut().await?;
        let through = through.unwrap_or(cut);
        if !(0..=cut).contains(&through) {
            return Err(PlanError::InvalidRequest);
        }
        let mut entries: Vec<EvidenceEntry> = Vec::new();
        loop {
            let after = entries.last().map_or(0, |entry| entry.sequence);
            let rows = sqlx::query_as::<_, EvidenceRow>(
                "SELECT * FROM audit_evidence
                 WHERE sequence > $1 AND sequence <= $2 AND ($3::text IS NULL OR workload = $3)
                 ORDER BY sequence LIMIT $4",
            )
            .bind(after)
            .bind(through)
            .bind(workload.map(Slug::as_str))
            .bind(EXPORT_BATCH)
            .fetch_all(&self.pool)
            .await
            .map_err(PlanError::storage)?;
            if rows.is_empty() {
                return Ok((through, entries));
            }
            for row in rows {
                entries.push(row.decode()?);
            }
        }
    }

    pub async fn evidence_cut(&self) -> Result<i64, PlanError> {
        let mut tx = self.pool.begin().await.map_err(PlanError::storage)?;
        sqlx::query(EVIDENCE_CUT_LOCK)
            .execute(&mut *tx)
            .await
            .map_err(PlanError::storage)?;
        let cut = sqlx::query_scalar("SELECT COALESCE(max(sequence), 0) FROM audit_evidence")
            .fetch_one(&mut *tx)
            .await
            .map_err(PlanError::storage)?;
        tx.commit().await.map_err(PlanError::storage)?;
        Ok(cut)
    }

    /// Record counts and time bounds per evidence kind up to a stable cut.
    pub async fn evidence_inventory(
        &self,
        through: i64,
    ) -> Result<BTreeMap<String, (i64, i64, i64)>, PlanError> {
        let rows: Vec<(String, i64, i64, i64)> = sqlx::query_as(
            "SELECT kind, count(*), min(occurred_at_ms), max(occurred_at_ms) FROM audit_evidence
             WHERE sequence <= $1 GROUP BY kind",
        )
        .bind(through)
        .fetch_all(&self.pool)
        .await
        .map_err(PlanError::storage)?;
        Ok(rows
            .into_iter()
            .map(|(kind, count, first, last)| (kind, (count, first, last)))
            .collect())
    }
}
