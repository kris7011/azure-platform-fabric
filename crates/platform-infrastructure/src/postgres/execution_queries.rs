use platform_application::execution::{
    ExecutionError, RECONCILE_WORKLOAD,
    queries::{
        AttemptDetails, DesiredState, ExecutionReader, JobDetails, JobResult, PageSize,
        WorkloadExecution,
    },
};
use platform_domain::Slug;
use sqlx::{FromRow, Row, postgres::PgRow};
use uuid::Uuid;

use super::{Postgres, execution::storage};

fn job(row: PgRow) -> Result<JobDetails, ExecutionError> {
    let decode = || {
        let message: String = row.try_get("message_type")?;
        let result = row
            .try_get::<Option<String>, _>("disposition")?
            .map(|disposition| {
                Ok::<_, sqlx::Error>(JobResult {
                    disposition,
                    owner: row.try_get("owner")?,
                    environment: row.try_get("environment")?,
                })
            })
            .transpose()?;
        Ok(JobDetails {
            job_id: row.try_get("job_id")?,
            source_event_id: row.try_get("source_event_id")?,
            stream_id: row.try_get("stream_id")?,
            stream_version: row.try_get("stream_version")?,
            correlation_id: row.try_get("correlation_id")?,
            command_id: row.try_get("command_id")?,
            handler: if message == RECONCILE_WORKLOAD {
                RECONCILE_WORKLOAD
            } else {
                "unsupported"
            },
            schema_version: row.try_get("schema_version")?,
            state: row.try_get("state")?,
            attempt_count: row.try_get("attempt_count")?,
            max_attempts: row.try_get("max_attempts")?,
            attempt_limit: row.try_get("attempt_limit")?,
            eligible_at_ms: row.try_get("eligible_at_ms")?,
            created_at_ms: row.try_get("created_at_ms")?,
            updated_at_ms: row.try_get("updated_at_ms")?,
            completed_at_ms: row.try_get("completed_at_ms")?,
            lease_owner: row.try_get("lease_owner")?,
            lease_expires_at_ms: row.try_get("lease_expires_at_ms")?,
            error_class: row.try_get("error_class")?,
            result,
        })
    };
    decode().map_err(storage)
}

#[derive(FromRow)]
struct AttemptRow {
    generation: i64,
    worker_id: Uuid,
    started_at_ms: i64,
    ended_at_ms: Option<i64>,
    outcome: String,
    error_class: Option<String>,
}

impl ExecutionReader for Postgres {
    async fn workload_execution(
        &self,
        name: &Slug,
    ) -> Result<Option<WorkloadExecution>, ExecutionError> {
        let row = sqlx::query(
            "SELECT w.stream_version AS intent_version, o.message_id, j.job_id,
                 COALESCE(j.state, CASE WHEN o.message_id IS NULL THEN 'no_execution' ELSE 'accepted' END) AS state,
                 d.stream_version AS desired_version, d.job_id AS desired_job_id, r.owner, r.environment
             FROM workload_projection w
             LEFT JOIN workload_events e ON e.stream_id = w.name AND e.stream_version = w.stream_version
             LEFT JOIN execution_outbox o ON o.source_event_id = e.event_id
             LEFT JOIN execution_jobs j ON j.job_id = o.message_id
             LEFT JOIN workload_desired_state d ON d.stream_id = w.name
             LEFT JOIN execution_receipts r ON r.job_id = d.job_id WHERE w.name = $1",
        ).bind(name.as_str()).fetch_optional(&self.pool).await.map_err(storage)?;
        row.map(|row| {
            let desired_state = row
                .try_get::<Option<i64>, _>("desired_version")?
                .map(|version| {
                    Ok::<_, sqlx::Error>(DesiredState {
                        version,
                        job_id: row.try_get("desired_job_id")?,
                        owner: row.try_get("owner")?,
                        environment: row.try_get("environment")?,
                    })
                })
                .transpose()?;
            Ok(WorkloadExecution {
                intent_version: row.try_get("intent_version")?,
                state: row.try_get("state")?,
                message_id: row.try_get("message_id")?,
                job_id: row.try_get("job_id")?,
                desired_state,
            })
        })
        .transpose()
        .map_err(storage)
    }

    async fn job(&self, id: Uuid) -> Result<Option<JobDetails>, ExecutionError> {
        sqlx::query("SELECT * FROM execution_job_status WHERE job_id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?
            .map(job)
            .transpose()
    }

    async fn workload_jobs(
        &self,
        name: &Slug,
        after: i64,
        size: PageSize,
    ) -> Result<Vec<JobDetails>, ExecutionError> {
        sqlx::query("SELECT * FROM execution_job_status WHERE stream_id = $1 AND stream_version > $2 ORDER BY stream_version LIMIT $3")
            .bind(name.as_str()).bind(after).bind(size.with_lookahead())
            .fetch_all(&self.pool).await.map_err(storage)?.into_iter().map(job).collect()
    }

    async fn attempts(
        &self,
        id: Uuid,
        after: i64,
        size: PageSize,
    ) -> Result<Vec<AttemptDetails>, ExecutionError> {
        let rows = sqlx::query_as::<_, AttemptRow>(
            "SELECT generation, worker_id, outcome, error_class,
                 floor(extract(epoch FROM started_at) * 1000)::bigint AS started_at_ms,
                 floor(extract(epoch FROM ended_at) * 1000)::bigint AS ended_at_ms
             FROM execution_attempts WHERE job_id = $1 AND generation > $2 ORDER BY generation LIMIT $3",
        ).bind(id).bind(after).bind(size.with_lookahead()).fetch_all(&self.pool).await.map_err(storage)?;
        Ok(rows
            .into_iter()
            .map(|row| AttemptDetails {
                generation: row.generation,
                worker_id: row.worker_id,
                started_at_ms: row.started_at_ms,
                ended_at_ms: row.ended_at_ms,
                outcome: row.outcome,
                error_class: row.error_class,
            })
            .collect())
    }

    async fn dead_letters(
        &self,
        after: Uuid,
        size: PageSize,
    ) -> Result<Vec<JobDetails>, ExecutionError> {
        sqlx::query("SELECT * FROM execution_job_status WHERE state = 'dead_lettered' AND job_id > $1 ORDER BY job_id LIMIT $2")
            .bind(after).bind(size.with_lookahead()).fetch_all(&self.pool).await.map_err(storage)?.into_iter().map(job).collect()
    }
}
