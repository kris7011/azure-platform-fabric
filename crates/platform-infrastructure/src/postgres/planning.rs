use platform_application::{
    EventRecord,
    access::PrincipalId,
    planning::{
        Approval, Binding, Operation, Plan, PlanError, PlanningStore, PlanningTransaction, Source,
    },
};
use platform_domain::Slug;
use sqlx::{FromRow, Postgres as Pg, Transaction, types::Json};
use uuid::Uuid;

use super::{
    Postgres,
    events::{EventRow, lock_stream},
};

pub struct PostgresPlanning {
    tx: Transaction<'static, Pg>,
    workload: Slug,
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
        })
    }
}

#[derive(FromRow)]
struct ApprovalRow {
    operation: String,
    binding: Json<Binding>,
    approver_tenant: Uuid,
    approver_object: Uuid,
    expires_at_ms: i64,
    consumed_at_ms: Option<i64>,
    consumer_tenant: Option<Uuid>,
    consumer_object: Option<Uuid>,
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
        let row: ApprovalRow = sqlx::query_as(
            "SELECT operation, binding, approver_tenant, approver_object, expires_at_ms, consumed_at_ms,
                    consumer_tenant, consumer_object FROM azure_infrastructure_approvals
             WHERE approval_id = $1 AND plan_id = $2",
        )
        .bind(id)
        .bind(plan_id)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?
        .ok_or(PlanError::NotFound)?;

        Ok(Approval {
            id,
            plan_id: plan_id.into(),
            approved_by: PrincipalId {
                tenant_id: row.approver_tenant,
                object_id: row.approver_object,
            },
            operation: match row.operation.as_str() {
                "what_if" => Operation::WhatIf,
                "apply" => Operation::Apply,
                _ => return Err(PlanError::Mismatch),
            },
            binding: row.binding.0,
            expires_at_ms: row.expires_at_ms,
            consumed_at_ms: row.consumed_at_ms,
            consumed_by: row.consumer_tenant.zip(row.consumer_object).map(
                |(tenant_id, object_id)| PrincipalId {
                    tenant_id,
                    object_id,
                },
            ),
        })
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
        Ok(())
    }

    async fn consume(&mut self, id: Uuid, actor: PrincipalId) -> Result<(), PlanError> {
        let updated = sqlx::query(
            "WITH instant(ms) AS MATERIALIZED (SELECT floor(EXTRACT(EPOCH FROM clock_timestamp()) * 1000)::bigint)
             UPDATE azure_infrastructure_approvals SET consumed_at_ms = instant.ms, consumer_tenant = $2, consumer_object = $3
             FROM instant WHERE approval_id = $1 AND consumed_at_ms IS NULL AND expires_at_ms > instant.ms",
        )
        .bind(id)
        .bind(actor.tenant_id)
        .bind(actor.object_id)
        .execute(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?;
        // The stream lock serializes consumption. The earlier read already ruled out replay.
        if updated.rows_affected() != 1 {
            return Err(PlanError::Expired);
        }
        Ok(())
    }

    async fn commit(self) -> Result<(), PlanError> {
        self.tx.commit().await.map_err(PlanError::storage)
    }
}
