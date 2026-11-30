//! Reads a complete database and recomputes everything that can be recomputed. Cost records are read
//! under the import lock and everything else in one snapshot. Used after a restore, so it never
//! trusts that a copy succeeded because a tool reported success.

use std::{collections::BTreeMap, fmt::Write as _};

use platform_application::{
    evidence::Evidence,
    finops::{BudgetEvaluation, FinOpsStore, FinOpsTransaction},
    governance::{Evaluation, PolicyException},
    planning::{Plan, PlanError},
    recovery::{Check, IntegrityReport, LastEvent, RecoveryReport},
};
use platform_domain::{Aggregate, Slug};
use sqlx::{FromRow, PgConnection, types::Json};
use uuid::Uuid;

use super::{
    Postgres,
    events::EventRow,
    evidence::{EvidenceRow, insert_evidence},
    planning::ApprovalRow,
};

const BATCH: i64 = 256;

/// Relations that constraints cannot express, or that a partial copy could break. Each query returns
/// the number of rows examined and the number that violate the rule.
const RELATIONS: [(&str, &str); 9] = [
    (
        "command_receipts",
        "SELECT count(*), count(*) FILTER (WHERE e.event_id IS NULL)
         FROM workload_command_receipts r LEFT JOIN workload_events e USING (command_id, event_id)",
    ),
    (
        "outbox",
        "SELECT count(*), count(*) FILTER (WHERE (o.dispatched_at IS NOT NULL) <> (j.job_id IS NOT NULL))
         FROM execution_outbox o LEFT JOIN execution_jobs j ON j.job_id = o.message_id",
    ),
    (
        "execution_jobs",
        "SELECT count(*), count(*) FILTER (WHERE (j.state = 'succeeded') <> (r.job_id IS NOT NULL)
             OR j.attempt_count <> (SELECT count(*) FROM execution_attempts a WHERE a.job_id = j.job_id))
         FROM execution_jobs j LEFT JOIN execution_receipts r USING (job_id)",
    ),
    (
        "execution_receipts",
        "SELECT count(*), count(*) FILTER (WHERE e.payload->>'owner' IS DISTINCT FROM r.owner
             OR e.payload->>'environment' IS DISTINCT FROM r.environment)
         FROM execution_receipts r JOIN execution_outbox o ON o.message_id = r.job_id
         JOIN workload_events e ON e.event_id = o.source_event_id",
    ),
    (
        "desired_state",
        "SELECT count(*), count(*) FILTER (WHERE d.stream_version IS DISTINCT FROM l.stream_version)
         FROM (SELECT stream_id, max(stream_version) AS stream_version FROM execution_job_status
               WHERE disposition IS NOT NULL GROUP BY stream_id) l
         FULL JOIN workload_desired_state d USING (stream_id)",
    ),
    (
        "approval_governance",
        "SELECT count(*), count(*) FILTER (WHERE p.record->>'evaluation_digest' IS DISTINCT FROM g.evaluation_digest
             OR p.policy_digest IS DISTINCT FROM g.policy_digest)
         FROM approval_governance g LEFT JOIN policy_evaluations p USING (evaluation_id)",
    ),
    (
        "cost_datasets",
        "SELECT count(*), count(*) FILTER (WHERE d.record_count < (SELECT count(*) FROM cost_records c
             WHERE c.dataset_id = d.dataset_id)) FROM cost_datasets d",
    ),
    (
        "cost_allocation_runs",
        "SELECT count(*), count(*) FILTER (WHERE
             r.allocated_micros <> (SELECT COALESCE(sum(l.amount_micros), 0) FROM cost_allocation_lines l
                 WHERE l.run_id = r.run_id AND l.kind <> 'unallocated')
             OR r.unallocated_micros <> (SELECT COALESCE(sum(l.amount_micros), 0) FROM cost_allocation_lines l
                 WHERE l.run_id = r.run_id AND l.kind = 'unallocated')
             OR r.source_micros <> r.allocated_micros + r.unallocated_micros)
         FROM cost_allocation_runs r",
    ),
    (
        "policy_enforcement",
        "SELECT count(*), count(*) FILTER (WHERE b.policy_digest IS NULL)
         FROM policy_enforcement e LEFT JOIN policy_bundles b USING (policy_digest)",
    ),
];

struct History {
    projection: String,
    check: Check,
    last: Option<LastEvent>,
}

fn line(output: &mut String, name: &str, owner: &str, environment: Option<&str>, version: i64) {
    let environment = environment.unwrap_or("-");
    writeln!(output, "{name}|{owner}|{environment}|{version}").expect("writing to a string");
}

/// Replays every stream from its first event. A gap, a decode error or an invalid transition counts
/// as a violation and excludes the rest of that stream.
async fn replay(connection: &mut PgConnection) -> Result<History, sqlx::Error> {
    let mut history = History {
        projection: String::new(),
        check: Check::default(),
        last: None,
    };
    let mut cursor = (String::new(), 0_i64);
    let mut current: Option<(Slug, Option<Aggregate>)> = None;
    loop {
        let rows = sqlx::query_as::<_, EventRow>(
            "SELECT * FROM workload_events WHERE (stream_id, stream_version) > ($1, $2)
             ORDER BY stream_id, stream_version LIMIT $3",
        )
        .bind(&cursor.0)
        .bind(cursor.1)
        .bind(BATCH)
        .fetch_all(&mut *connection)
        .await?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            cursor = row.position();
            history.check.records += 1;
            let Ok(record) = row.decode() else {
                history.check.violations += 1;
                continue;
            };
            if history
                .last
                .as_ref()
                .is_none_or(|last| record.timestamp_unix_ms >= last.occurred_at_ms)
            {
                history.last = Some(LastEvent {
                    event_id: record.event_id,
                    occurred_at_ms: record.timestamp_unix_ms,
                });
            }
            let started = current
                .as_ref()
                .is_some_and(|(name, _)| *name == record.stream_id);
            if !started {
                finish(&mut history.projection, current.take());
                current = Some((record.stream_id.clone(), None));
            }
            let Some((_, state)) = &mut current else {
                continue;
            };
            match Aggregate::apply(state.as_ref(), record.stream_version, &record.event) {
                Ok(next) => *state = Some(next),
                Err(_) => history.check.violations += 1,
            }
        }
    }
    finish(&mut history.projection, current);
    Ok(history)
}

fn finish(projection: &mut String, stream: Option<(Slug, Option<Aggregate>)>) {
    if let Some((name, Some(state))) = stream {
        let environment = state.environment().map(|environment| environment.as_str());
        line(
            projection,
            name.as_str(),
            state.owner().as_str(),
            environment,
            state.version(),
        );
    }
}

fn check(valid: impl Iterator<Item = bool>) -> Check {
    valid.fold(Check::default(), |total, valid| Check {
        records: total.records + 1,
        violations: total.violations + i64::from(!valid),
    })
}

async fn documents(
    connection: &mut PgConnection,
    checks: &mut BTreeMap<&'static str, Check>,
) -> Result<(), sqlx::Error> {
    // A document that no longer decodes is a violation, so the columns are read as plain JSON.
    let plans: Vec<Json<serde_json::Value>> =
        sqlx::query_scalar("SELECT record FROM azure_infrastructure_plans")
            .fetch_all(&mut *connection)
            .await?;
    let valid = plans.into_iter().map(|Json(plan)| {
        serde_json::from_value::<Plan>(plan).is_ok_and(|plan| plan.verify().is_ok())
    });
    checks.insert("infrastructure_plans", check(valid));

    let approvals = sqlx::query("SELECT * FROM azure_approval_status")
        .fetch_all(&mut *connection)
        .await?;
    let valid = approvals
        .iter()
        .map(|row| ApprovalRow::from_row(row).is_ok_and(|row| row.decode().is_ok()));
    checks.insert("approvals", check(valid));

    let evaluations: Vec<Json<serde_json::Value>> =
        sqlx::query_scalar("SELECT record FROM policy_evaluations")
            .fetch_all(&mut *connection)
            .await?;
    let valid = evaluations.into_iter().map(|Json(evaluation)| {
        serde_json::from_value::<Evaluation>(evaluation)
            .is_ok_and(|evaluation| evaluation.verify().is_ok())
    });
    checks.insert("policy_evaluations", check(valid));

    let exceptions: Vec<Json<serde_json::Value>> =
        sqlx::query_scalar("SELECT record FROM policy_exceptions")
            .fetch_all(&mut *connection)
            .await?;
    let valid = exceptions
        .into_iter()
        .map(|Json(exception)| serde_json::from_value::<PolicyException>(exception).is_ok());
    checks.insert("policy_exceptions", check(valid));

    let budgets: Vec<Json<serde_json::Value>> =
        sqlx::query_scalar("SELECT record FROM budget_evaluations")
            .fetch_all(&mut *connection)
            .await?;
    let valid = budgets
        .into_iter()
        .map(|Json(budget)| serde_json::from_value::<BudgetEvaluation>(budget).is_ok());
    checks.insert("budget_evaluations", check(valid));

    let mut evidence = Check::default();
    let mut after = 0_i64;
    loop {
        let rows = sqlx::query_as::<_, EvidenceRow>(
            "SELECT * FROM audit_evidence WHERE sequence > $1 ORDER BY sequence LIMIT $2",
        )
        .bind(after)
        .bind(BATCH)
        .fetch_all(&mut *connection)
        .await?;
        let Some(last) = rows.last() else { break };
        after = last.sequence();
        evidence.records += rows.len() as i64;
        let invalid = rows.into_iter().filter_map(|row| row.decode().err());
        evidence.violations += invalid.count() as i64;
    }
    checks.insert("audit_evidence", evidence);
    Ok(())
}

impl Postgres {
    /// Verifies the stored state. Findings are counts, so no stored value leaves the database.
    pub async fn verify_integrity(&self) -> Result<IntegrityReport, PlanError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(PlanError::storage)?;
        let mut checks = BTreeMap::new();
        let history = replay(&mut tx).await.map_err(PlanError::storage)?;
        checks.insert("workload_events", history.check);
        let rows: Vec<(String, String, Option<String>, i64)> = sqlx::query_as(
            "SELECT name::text, owner::text, environment, stream_version FROM workload_projection ORDER BY name",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(PlanError::storage)?;
        let mut stored = String::new();
        for (name, owner, environment, version) in &rows {
            line(&mut stored, name, owner, environment.as_deref(), *version);
        }
        for (name, query) in RELATIONS {
            let (records, violations): (i64, i64) = sqlx::query_as(query)
                .fetch_one(&mut *tx)
                .await
                .map_err(PlanError::storage)?;
            checks.insert(
                name,
                Check {
                    records,
                    violations,
                },
            );
        }
        documents(&mut tx, &mut checks)
            .await
            .map_err(PlanError::storage)?;
        tx.commit().await.map_err(PlanError::storage)?;
        checks.insert("cost_records", self.verify_costs().await?);
        Ok(IntegrityReport::new(
            checks,
            &history.projection,
            &stored,
            history.last,
        ))
    }

    /// Recomputes each record digest through the reader that allocation uses. The count is taken under
    /// the lock that imports hold, so a concurrent import cannot make up for a damaged record.
    async fn verify_costs(&self) -> Result<Check, PlanError> {
        let mut tx = self.begin_finops().await.map_err(PlanError::storage)?;
        let groups: Vec<(String, i64)> = sqlx::query_as(
            "SELECT billing_period, count(*) FROM cost_records GROUP BY billing_period ORDER BY 1",
        )
        .fetch_all(&mut *tx.0)
        .await
        .map_err(PlanError::storage)?;
        let rows: i64 = groups.iter().map(|(_, rows)| rows).sum();
        let mut verified = 0;
        for (period, _) in groups {
            let Ok(period) = period.parse() else { continue };
            for group in tx.groups(period).await.map_err(PlanError::storage)? {
                if let Ok(records) = tx.cost_records(group).await {
                    verified += records.len() as i64;
                }
            }
        }
        Ok(Check {
            records: rows,
            violations: (rows - verified).max(0),
        })
    }

    /// Records what one local exercise observed. Repeating the same report is harmless.
    pub async fn record_recovery(
        &self,
        report: &RecoveryReport,
        correlation_id: Uuid,
    ) -> Result<Evidence, PlanError> {
        let evidence = report
            .evidence(correlation_id)
            .map_err(PlanError::storage)?;
        let mut tx = self.pool.begin().await.map_err(PlanError::storage)?;
        insert_evidence(&mut tx, &evidence).await?;
        tx.commit().await.map_err(PlanError::storage)?;
        Ok(evidence)
    }
}
