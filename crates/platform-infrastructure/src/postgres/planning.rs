use platform_application::{
    EventRecord,
    access::PrincipalId,
    execution::queries::PageSize,
    governance::GovernanceBinding,
    planning::{
        Approval, Binding, Operation, Plan, PlanError, PlanReader, PlanningStore,
        PlanningTransaction, Source,
    },
};
use platform_domain::Slug;
use sqlx::{FromRow, Postgres as Pg, Transaction, types::Json};
use uuid::Uuid;

use super::{
    Postgres,
    events::{EventRow, lock_stream},
};
use crate::telemetry::metrics::Metrics;

pub struct PostgresPlanning {
    pub(super) tx: Transaction<'static, Pg>,
    pub(super) workload: Slug,
    pub(super) metrics: Metrics,
}

impl PlanningStore for Postgres {
    type Transaction = PostgresPlanning;

    async fn begin_plan(&self, name: &Slug) -> Result<Self::Transaction, PlanError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await
            .map_err(PlanError::storage)?;
        lock_stream(&mut tx, name)
            .await
            .map_err(PlanError::storage)?;
        Ok(PostgresPlanning {
            tx,
            workload: name.clone(),
            metrics: self.metrics.clone(),
        })
    }
}

impl PlanReader for Postgres {
    async fn plans(
        &self,
        workload: &Slug,
        teams: &[String],
        after: i64,
        size: PageSize,
    ) -> Result<Vec<Plan>, PlanError> {
        // A plan is sealed for the newest revision, so new plans always sort last.
        let rows: Vec<Json<Plan>> = sqlx::query_scalar(
            "SELECT p.record FROM azure_infrastructure_plans p
             JOIN workload_events e ON e.event_id = p.source_event_id
             WHERE e.stream_id = $1 AND p.record->'content'->>'owner' = ANY($2)
             ORDER BY e.stream_version, (p.record->>'created_at_ms')::bigint, p.plan_id
             OFFSET $3 LIMIT $4",
        )
        .bind(workload.as_str())
        .bind(teams)
        .bind(after)
        .bind(size.with_lookahead())
        .fetch_all(&self.pool)
        .await
        .map_err(PlanError::storage)?;
        rows.into_iter()
            .map(|Json(plan)| {
                plan.verify()?;
                Ok(plan)
            })
            .collect()
    }
}

#[derive(FromRow)]
pub(super) struct ApprovalRow {
    approval_id: Uuid,
    plan_id: String,
    operation: String,
    binding: Json<Binding>,
    approver_tenant: Uuid,
    approver_object: Uuid,
    expires_at_ms: i64,
    consumed_at_ms: Option<i64>,
    consumer_tenant: Option<Uuid>,
    consumer_object: Option<Uuid>,
    evaluation_id: Option<Uuid>,
    evaluation_digest: Option<String>,
    policy_digest: Option<String>,
}

impl ApprovalRow {
    pub(super) fn decode(self) -> Result<Approval, PlanError> {
        let governance = match (
            self.evaluation_id,
            self.evaluation_digest,
            self.policy_digest,
        ) {
            (Some(evaluation_id), Some(evaluation_digest), Some(policy_digest)) => {
                Some(GovernanceBinding {
                    evaluation_id,
                    evaluation_digest,
                    policy_digest,
                })
            }
            _ => None,
        };
        Ok(Approval {
            id: self.approval_id,
            plan_id: self.plan_id,
            approved_by: PrincipalId {
                tenant_id: self.approver_tenant,
                object_id: self.approver_object,
            },
            operation: match self.operation.as_str() {
                "what_if" => Operation::WhatIf,
                "apply" => Operation::Apply,
                _ => return Err(PlanError::Mismatch),
            },
            binding: self.binding.0,
            expires_at_ms: self.expires_at_ms,
            consumed_at_ms: self.consumed_at_ms,
            consumed_by: self.consumer_tenant.zip(self.consumer_object).map(
                |(tenant_id, object_id)| PrincipalId {
                    tenant_id,
                    object_id,
                },
            ),
            governance,
        })
    }
}

impl PlanningTransaction for PostgresPlanning {
    async fn head(&mut self) -> Result<EventRecord, PlanError> {
        let event = sqlx::query_as::<_, EventRow>(
            "SELECT * FROM workload_events WHERE stream_id = $1 ORDER BY stream_version DESC LIMIT 1",
        )
        .bind(self.workload.as_str())
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?
        .ok_or(PlanError::NotFound)?;
        event.decode().map_err(PlanError::storage)
    }

    async fn source(&mut self, event: EventRecord) -> Result<Source, PlanError> {
        let (receipt_job_id, owner, environment): (Uuid, String, String) = sqlx::query_as(
            "SELECT r.job_id, r.owner, r.environment FROM execution_receipts r
             JOIN execution_jobs j ON j.job_id = r.job_id
             JOIN execution_outbox o ON o.message_id = j.job_id
             WHERE o.source_event_id = $1 AND r.disposition = 'applied' AND j.state = 'succeeded'
               AND o.message_type = $2 AND o.schema_version = $3",
        )
        .bind(event.event_id)
        .bind(platform_application::execution::RECONCILE_WORKLOAD)
        .bind(platform_application::execution::HANDLER_VERSION)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?
        .ok_or(PlanError::SourceNotReady)?;
        if event.event.owner().as_str() != owner
            || event.event.environment().map(|env| env.as_str()) != Some(&environment)
        {
            return Err(PlanError::Mismatch);
        }
        Ok(Source {
            event,
            receipt_job_id,
        })
    }

    async fn now(&mut self) -> Result<i64, PlanError> {
        sqlx::query_scalar("SELECT floor(EXTRACT(EPOCH FROM clock_timestamp()) * 1000)::bigint")
            .fetch_one(&mut *self.tx)
            .await
            .map_err(PlanError::storage)
    }

    async fn plan(&mut self, id: &str) -> Result<Option<Plan>, PlanError> {
        let record: Option<Json<Plan>> = sqlx::query_scalar(
            "SELECT p.record FROM azure_infrastructure_plans p
             JOIN workload_events e ON e.event_id = p.source_event_id
             WHERE p.plan_id = $1 AND e.stream_id = $2",
        )
        .bind(id)
        .bind(self.workload.as_str())
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?;
        Ok(record.map(|Json(plan)| plan))
    }

    async fn insert_plan(&mut self, plan: &Plan) -> Result<(), PlanError> {
        sqlx::query(
            "INSERT INTO azure_infrastructure_plans (plan_id, source_event_id, receipt_job_id, record)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(&plan.id)
        .bind(plan.content.event_id)
        .bind(plan.content.receipt_job_id)
        .bind(Json(plan))
        .execute(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?;
        Ok(())
    }

    async fn approval(&mut self, id: Uuid, plan_id: &str) -> Result<Approval, PlanError> {
        sqlx::query_as::<_, ApprovalRow>(
            "SELECT * FROM azure_approval_status WHERE approval_id = $1 AND plan_id = $2",
        )
        .bind(id)
        .bind(plan_id)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?
        .ok_or(PlanError::NotFound)?
        .decode()
    }

    async fn insert_approval(&mut self, approval: &Approval) -> Result<(), PlanError> {
        sqlx::query(
            "INSERT INTO azure_infrastructure_approvals
             (approval_id, plan_id, operation, binding, approver_tenant, approver_object, expires_at_ms)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(approval.id)
        .bind(&approval.plan_id)
        .bind(match approval.operation { Operation::WhatIf => "what_if", Operation::Apply => "apply" })
        .bind(Json(&approval.binding))
        .bind(approval.approved_by.tenant_id)
        .bind(approval.approved_by.object_id)
        .bind(approval.expires_at_ms)
        .execute(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?;
        if let Some(governance) = &approval.governance {
            sqlx::query(
                "INSERT INTO approval_governance (approval_id, evaluation_id, evaluation_digest, policy_digest)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(approval.id)
            .bind(governance.evaluation_id)
            .bind(&governance.evaluation_digest)
            .bind(&governance.policy_digest)
            .execute(&mut *self.tx)
            .await
            .map_err(PlanError::storage)?;
        }
        Ok(())
    }

    async fn consume(
        &mut self,
        id: Uuid,
        actor: PrincipalId,
        valid_until_ms: i64,
    ) -> Result<i64, PlanError> {
        // The same clock reading decides approval, evaluation and exception expiry.
        sqlx::query_scalar(
            "WITH instant(ms) AS MATERIALIZED (SELECT floor(EXTRACT(EPOCH FROM clock_timestamp()) * 1000)::bigint)
             UPDATE azure_infrastructure_approvals SET consumed_at_ms = instant.ms, consumer_tenant = $2, consumer_object = $3
             FROM instant WHERE approval_id = $1 AND consumed_at_ms IS NULL AND expires_at_ms > instant.ms AND $4 > instant.ms
             RETURNING consumed_at_ms",
        )
        .bind(id)
        .bind(actor.tenant_id)
        .bind(actor.object_id)
        .bind(valid_until_ms)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?
        // The stream lock serializes consumption. The earlier read already ruled out replay.
        .ok_or(PlanError::Expired)
    }

    async fn commit(self) -> Result<(), PlanError> {
        self.tx.commit().await.map_err(PlanError::storage)
    }
}
