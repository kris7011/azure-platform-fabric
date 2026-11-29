use std::time::Duration;

use platform_application::execution::{
    ClaimedJob, DesiredSpec, ExecutionError, ExecutionStore, HANDLER_VERSION, Lease,
    RECONCILE_WORKLOAD, RetryPolicy,
};
use platform_domain::{
    Manifest, Workload,
    execution::{Failure, JobState},
};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::{Postgres, events::EventRow};

pub(super) fn storage(error: sqlx::Error) -> ExecutionError {
    let transient = match &error {
        sqlx::Error::Database(error) => error.code().is_some_and(|code| {
            code.starts_with("08")
                || matches!(
                    code.as_ref(),
                    "40001" | "40P01" | "55P03" | "57014" | "57P01" | "57P02" | "57P03" | "53300"
                )
        }),
        sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed => true,
        _ => false,
    };
    ExecutionError::Storage {
        class: if transient {
            Failure::TransientStorage
        } else {
            Failure::PermanentHandler
        },
        source: Box::new(error),
    }
}

#[derive(FromRow)]
struct LockedJob {
    job_id: Uuid,
    attempt_count: i64,
    attempt_limit: i64,
    max_attempts: i16,
}

impl LockedJob {
    fn attempts_in_cycle(&self) -> i64 {
        self.attempt_count - (self.attempt_limit - i64::from(self.max_attempts))
    }
}

impl Postgres {
    pub async fn has_execution_schema(&self) -> Result<bool, sqlx::Error> {
        let latest = super::MIGRATOR
            .iter()
            .last()
            .expect("execution migration is embedded");
        let installed: Option<(i64, Vec<u8>, bool)> = sqlx::query_as(
            "SELECT version, checksum, success FROM _sqlx_migrations ORDER BY version DESC LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(installed.is_some_and(|(version, checksum, success)| {
            success && version == latest.version && checksum == latest.checksum.as_ref()
        }))
    }

    async fn dispatch_batch(&self, max_attempts: i16, repair: bool) -> Result<u64, ExecutionError> {
        // One statement locks outbox rows, materializes their jobs and marks them dispatched.
        let result = sqlx::query(
            "WITH batch AS MATERIALIZED (
                 SELECT o.message_id FROM execution_outbox o
                 WHERE (NOT $2 AND o.dispatched_at IS NULL)
                    OR ($2 AND o.dispatched_at IS NOT NULL
                        AND NOT EXISTS (SELECT 1 FROM execution_jobs j WHERE j.job_id = o.message_id))
                 ORDER BY o.created_at, o.message_id LIMIT 64 FOR UPDATE OF o SKIP LOCKED
             ), jobs AS (
                 INSERT INTO execution_jobs (job_id, max_attempts, attempt_limit)
                 SELECT message_id, $1::smallint, $1::smallint FROM batch ON CONFLICT (job_id) DO NOTHING
             )
             UPDATE execution_outbox o SET dispatched_at = COALESCE(o.dispatched_at, clock_timestamp())
             FROM batch WHERE o.message_id = batch.message_id",
        ).bind(max_attempts).bind(repair).execute(&self.pool).await.map_err(storage)?;
        Ok(result.rows_affected())
    }
}

async fn lock_owned(
    connection: &mut PgConnection,
    lease: Lease,
) -> Result<Option<LockedJob>, ExecutionError> {
    let row = sqlx::query_as(
        "SELECT job_id, attempt_count, attempt_limit, max_attempts FROM execution_jobs
         WHERE job_id = $1 AND state = 'running' AND lease_owner = $2 AND attempt_count = $3 FOR UPDATE",
    ).bind(lease.job_id).bind(lease.worker_id).bind(lease.generation)
        .fetch_optional(&mut *connection).await.map_err(storage)?;
    if row.is_none() {
        return Ok(None);
    }
    // Check time after acquiring the lock, including time spent blocked behind another transaction.
    let valid: bool = sqlx::query_scalar(
        "SELECT lease_expires_at > clock_timestamp() FROM execution_jobs WHERE job_id = $1",
    )
    .bind(lease.job_id)
    .fetch_one(connection)
    .await
    .map_err(storage)?;
    Ok(row.filter(|_| valid))
}

async fn finish_attempt(
    connection: &mut PgConnection,
    job: &LockedJob,
    target: JobState,
    failure: Option<Failure>,
    delay_ms: i64,
) -> Result<(), ExecutionError> {
    let state = target.as_str();
    let error = failure.map(Failure::as_str);
    let result = sqlx::query(
        "UPDATE execution_attempts SET ended_at = clock_timestamp(), outcome = $3, error_class = $4
         WHERE job_id = $1 AND generation = $2 AND outcome = 'running'",
    )
    .bind(job.job_id)
    .bind(job.attempt_count)
    .bind(state)
    .bind(error)
    .execute(&mut *connection)
    .await
    .map_err(storage)?;
    if result.rows_affected() != 1 {
        return Err(ExecutionError::Invariant);
    }
    sqlx::query(
        "UPDATE execution_jobs SET state = $2, error_class = $3, lease_owner = NULL, lease_expires_at = NULL,
             updated_at = clock_timestamp(),
             completed_at = CASE WHEN $2 IN ('succeeded', 'dead_lettered') THEN clock_timestamp() END,
             eligible_at = CASE WHEN $2 = 'retry_scheduled'
                 THEN clock_timestamp() + $4::bigint * interval '1 millisecond' ELSE eligible_at END
         WHERE job_id = $1",
    ).bind(job.job_id).bind(state).bind(error).bind(delay_ms)
        .execute(connection).await.map_err(storage)?;
    Ok(())
}

async fn fail_attempt(
    connection: &mut PgConnection,
    job: &LockedJob,
    failure: Failure,
    policy: RetryPolicy,
) -> Result<(), ExecutionError> {
    let target = JobState::Running
        .fail(failure, job.attempt_count < job.attempt_limit)
        .map_err(|_| ExecutionError::Invariant)?;
    finish_attempt(
        connection,
        job,
        target,
        Some(failure),
        policy.delay_ms(job.job_id, job.attempts_in_cycle()),
    )
    .await
}

async fn apply_effect(
    connection: &mut PgConnection,
    job_id: Uuid,
    spec: DesiredSpec,
) -> Result<(), ExecutionError> {
    let applied = sqlx::query(
        "INSERT INTO workload_desired_state (stream_id, stream_version, job_id)
         SELECT e.stream_id, e.stream_version, o.message_id
         FROM execution_outbox o JOIN workload_events e ON e.event_id = o.source_event_id WHERE o.message_id = $1
         ON CONFLICT (stream_id) DO UPDATE SET stream_version = EXCLUDED.stream_version, job_id = EXCLUDED.job_id
         WHERE workload_desired_state.stream_version < EXCLUDED.stream_version",
    ).bind(job_id).execute(&mut *connection).await.map_err(storage)?.rows_affected() == 1;
    sqlx::query("INSERT INTO execution_receipts (job_id, owner, environment, disposition) VALUES ($1, $2, $3, $4)")
        .bind(job_id).bind(spec.owner.as_str()).bind(spec.environment.as_str())
        .bind(if applied { "applied" } else { "superseded" })
        .execute(connection).await.map_err(storage)?;
    Ok(())
}

impl ExecutionStore for Postgres {
    async fn dispatch(&self, max_attempts: i16) -> Result<u64, ExecutionError> {
        self.dispatch_batch(max_attempts, false).await
    }

    async fn restore_missing_jobs(&self, max_attempts: i16) -> Result<u64, ExecutionError> {
        self.dispatch_batch(max_attempts, true).await
    }

    async fn recover_expired(&self, policy: RetryPolicy) -> Result<u64, ExecutionError> {
        let mut tx = self.pool.begin().await.map_err(storage)?;
        let expired = sqlx::query_as::<_, LockedJob>(
            "SELECT job_id, attempt_count, attempt_limit, max_attempts FROM execution_jobs
             WHERE state = 'running' AND lease_expires_at <= statement_timestamp()
             ORDER BY lease_expires_at, job_id LIMIT 32 FOR UPDATE SKIP LOCKED",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(storage)?;
        for job in &expired {
            fail_attempt(&mut tx, job, Failure::LeaseExpired, policy).await?;
        }
        tx.commit().await.map_err(storage)?;
        Ok(expired.len() as u64)
    }

    async fn repair_desired_state(&self) -> Result<u64, ExecutionError> {
        // The latest durable successful receipt is sufficient to rebuild a missing artifact pointer.
        let result = sqlx::query(
            "WITH latest AS (
                 SELECT DISTINCT ON (s.stream_id) s.stream_id, s.stream_version, s.job_id
                 FROM execution_job_status s WHERE s.disposition IS NOT NULL
                 ORDER BY s.stream_id, s.stream_version DESC
             ), batch AS (
                 SELECT l.* FROM latest l LEFT JOIN workload_desired_state d USING (stream_id)
                 WHERE d.stream_version IS NULL OR d.stream_version < l.stream_version
                 ORDER BY l.stream_id LIMIT 64
             )
             INSERT INTO workload_desired_state (stream_id, stream_version, job_id) SELECT * FROM batch
             ON CONFLICT (stream_id) DO UPDATE SET stream_version = EXCLUDED.stream_version, job_id = EXCLUDED.job_id
             WHERE workload_desired_state.stream_version < EXCLUDED.stream_version",
        ).execute(&self.pool).await.map_err(storage)?;
        Ok(result.rows_affected())
    }

    async fn claim(
        &self,
        worker: Uuid,
        lease_for: Duration,
    ) -> Result<Option<ClaimedJob>, ExecutionError> {
        let mut tx = self.pool.begin().await.map_err(storage)?;
        let candidate: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT job_id, state FROM execution_jobs WHERE state IN ('pending', 'retry_scheduled')
             AND eligible_at <= statement_timestamp() AND attempt_count < attempt_limit
             ORDER BY eligible_at, job_id LIMIT 1 FOR UPDATE SKIP LOCKED",
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(storage)?;
        let Some((job_id, state)) = candidate else {
            return Ok(None);
        };
        let target = JobState::parse(&state)
            .ok_or(ExecutionError::Invariant)?
            .claim()
            .map_err(|_| ExecutionError::Invariant)?;
        let generation: i64 = sqlx::query_scalar(
            "UPDATE execution_jobs SET state = $4, attempt_count = attempt_count + 1, lease_owner = $2,
                 lease_expires_at = clock_timestamp() + $3::bigint * interval '1 millisecond',
                 updated_at = clock_timestamp(), error_class = NULL WHERE job_id = $1 RETURNING attempt_count",
        ).bind(job_id).bind(worker).bind(lease_for.as_millis() as i64).bind(target.as_str())
            .fetch_one(&mut *tx).await.map_err(storage)?;
        sqlx::query(
            "INSERT INTO execution_attempts (job_id, generation, worker_id) VALUES ($1, $2, $3)",
        )
        .bind(job_id)
        .bind(generation)
        .bind(worker)
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        let (event_id, correlation_id, handler, schema): (Uuid, Uuid, String, i16) = sqlx::query_as(
            "SELECT source_event_id, correlation_id, message_type, schema_version FROM execution_job_status WHERE job_id = $1",
        ).bind(job_id).fetch_one(&mut *tx).await.map_err(storage)?;
        let intent = if handler == RECONCILE_WORKLOAD && schema == HANDLER_VERSION {
            let row: EventRow = sqlx::query_as("SELECT * FROM workload_events WHERE event_id = $1")
                .bind(event_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(storage)?;
            row.decode()
                .map_err(|_| Failure::InvalidIntent)
                .and_then(|record| {
                    let environment = record.event.environment().ok_or(Failure::InvalidIntent)?;
                    Ok(Manifest {
                        workload: Workload {
                            name: record.stream_id,
                            owner: record.event.owner().clone(),
                        },
                        environment,
                    })
                })
        } else {
            Err(Failure::UnsupportedHandler)
        };
        tx.commit().await.map_err(storage)?;
        Ok(Some(ClaimedJob {
            lease: Lease {
                job_id,
                worker_id: worker,
                generation,
            },
            correlation_id,
            intent,
        }))
    }

    async fn renew(&self, lease: Lease, lease_for: Duration) -> Result<bool, ExecutionError> {
        let mut tx = self.pool.begin().await.map_err(storage)?;
        if lock_owned(&mut tx, lease).await?.is_none() {
            return Ok(false);
        }
        sqlx::query("UPDATE execution_jobs SET lease_expires_at = clock_timestamp() + $2::bigint * interval '1 millisecond', updated_at = clock_timestamp() WHERE job_id = $1")
            .bind(lease.job_id).bind(lease_for.as_millis() as i64).execute(&mut *tx).await.map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(true)
    }

    async fn settle(
        &self,
        lease: Lease,
        outcome: Result<DesiredSpec, Failure>,
        policy: RetryPolicy,
    ) -> Result<bool, ExecutionError> {
        let mut tx = self.pool.begin().await.map_err(storage)?;
        let Some(job) = lock_owned(&mut tx, lease).await? else {
            return Ok(false);
        };
        match outcome {
            Ok(effect) => {
                apply_effect(&mut tx, lease.job_id, effect).await?;
                let target = JobState::Running
                    .complete()
                    .map_err(|_| ExecutionError::Invariant)?;
                finish_attempt(&mut tx, &job, target, None, 0).await?;
            }
            Err(failure) => fail_attempt(&mut tx, &job, failure, policy).await?,
        }
        tx.commit().await.map_err(storage)?;
        Ok(true)
    }

    async fn requeue(&self, job_id: Uuid) -> Result<bool, ExecutionError> {
        let state = JobState::DeadLettered
            .requeue()
            .map_err(|_| ExecutionError::Invariant)?;
        let changed = sqlx::query(
            "UPDATE execution_jobs SET state = $2, attempt_limit = attempt_count + max_attempts,
                 eligible_at = clock_timestamp(), updated_at = clock_timestamp(), completed_at = NULL, error_class = NULL
             WHERE job_id = $1 AND state = 'dead_lettered' AND NOT EXISTS (SELECT 1 FROM execution_receipts WHERE job_id = $1)",
        ).bind(job_id).bind(state.as_str()).execute(&self.pool).await.map_err(storage)?;
        Ok(changed.rows_affected() == 1)
    }
}
