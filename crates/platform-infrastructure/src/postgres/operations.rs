//! Bounded operational measurements of durable state, and durable totals for administrative commands.

use std::{collections::BTreeMap, time::Duration};

use sqlx::{FromRow, PgConnection};
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};

use super::Postgres;
use crate::telemetry::metrics::StateFeed;

/// Counts stop here, so a very large backlog cannot make its own measurement expensive.
pub const COUNT_LIMIT: i64 = 10_000;
/// Streams compared per sample. A full sweep of N streams takes N / 200 samples.
pub const SWEEP_STREAMS: i64 = 200;
const STATEMENT_TIMEOUT: &str = "SET LOCAL statement_timeout = '1500ms'";
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(2);

macro_rules! names {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }

            fn parse(value: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|item| item.as_str() == value)
            }
        }
    };
}

names!(
    /// Administrative commands. The database rejects any other name.
    Operation {
        ProjectionRebuild => "projection_rebuild",
        CostImport => "cost_import",
        CostAllocation => "cost_allocation",
        BudgetEvaluation => "budget_evaluation",
        EvidenceExport => "evidence_export",
        JobRequeue => "job_requeue",
        IntegrityVerification => "integrity_verification",
        RecoveryRecord => "recovery_record",
    }
);

names!(OperationOutcome {
    Succeeded => "succeeded",
    Replayed => "replayed",
    Rejected => "rejected",
    Conflict => "conflict",
    ReconciliationFailed => "reconciliation_failed",
    Failed => "failed",
    BelowThresholds => "below_thresholds",
    ThresholdReached => "threshold_reached",
    BudgetReached => "budget_reached",
});

#[derive(Clone, Debug)]
pub struct OperationTotal {
    pub operation: &'static str,
    pub outcome: &'static str,
    pub total: u64,
    /// `None` while the total is zero.
    pub last_duration: Option<Duration>,
}

/// One bounded reading of durable state.
#[derive(Clone, Debug, Default)]
pub struct StateSample {
    pub outbox_pending: i64,
    pub jobs: [(&'static str, i64); 4],
    /// Seconds since the oldest undispatched message was written and the oldest due job became due.
    pub oldest_age: [(&'static str, f64); 2],
    /// `None` until the first complete sweep or the first discrepancy.
    pub discrepancies: Option<[(&'static str, i64); 3]>,
    pub operations: Vec<OperationTotal>,
}

/// Compares event heads with projections a slice at a time, in name order.
#[derive(Clone, Debug, Default)]
pub struct ProjectionSweep {
    cursor: String,
    current: Discrepancies,
    completed: Option<Discrepancies>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Discrepancies {
    missing: i64,
    behind: i64,
    ahead: i64,
}

impl Discrepancies {
    fn add(&mut self, head: Option<i64>, projected: Option<i64>) {
        match (head, projected) {
            (Some(_), None) => self.missing += 1,
            (Some(head), Some(projected)) if projected < head => self.behind += 1,
            (Some(head), Some(projected)) if projected > head => self.ahead += 1,
            // A projection without any event claims a version that no history supports.
            (None, Some(_)) => self.ahead += 1,
            _ => {}
        }
    }

    fn worst(self, other: Self) -> Self {
        Self {
            missing: self.missing.max(other.missing),
            behind: self.behind.max(other.behind),
            ahead: self.ahead.max(other.ahead),
        }
    }
}

#[derive(FromRow)]
struct SweepRow {
    name: String,
    head: Option<i64>,
    projected: Option<i64>,
}

impl ProjectionSweep {
    fn advance(&mut self, rows: Vec<SweepRow>) {
        let complete = (rows.len() as i64) < SWEEP_STREAMS;
        for row in rows {
            self.current.add(row.head, row.projected);
            self.cursor = row.name;
        }
        if complete {
            self.completed = Some(std::mem::take(&mut self.current));
            self.cursor.clear();
        }
    }

    /// A discrepancy shows immediately and clears only after a later complete sweep.
    fn report(&self) -> Option<[(&'static str, i64); 3]> {
        let found = self.current != Discrepancies::default();
        let state = match self.completed {
            Some(completed) => completed.worst(self.current),
            None if found => self.current,
            None => return None,
        };
        Some([
            ("missing", state.missing),
            ("behind", state.behind),
            ("ahead", state.ahead),
        ])
    }
}

#[derive(FromRow)]
struct QueueRow {
    outbox: i64,
    pending: i64,
    running: i64,
    retry_scheduled: i64,
    dead_lettered: i64,
    outbox_age: f64,
    job_age: f64,
}

// Every count uses a partial index and stops at the limit.
const QUEUE: &str = "SELECT
    (SELECT count(*) FROM (SELECT 1 FROM execution_outbox WHERE dispatched_at IS NULL LIMIT $1) s) AS outbox,
    (SELECT count(*) FROM (SELECT 1 FROM execution_jobs
        WHERE state IN ('pending', 'retry_scheduled') AND state = 'pending' LIMIT $1) s) AS pending,
    (SELECT count(*) FROM (SELECT 1 FROM execution_jobs WHERE state = 'running' LIMIT $1) s) AS running,
    (SELECT count(*) FROM (SELECT 1 FROM execution_jobs
        WHERE state IN ('pending', 'retry_scheduled') AND state = 'retry_scheduled' LIMIT $1) s) AS retry_scheduled,
    (SELECT count(*) FROM (SELECT 1 FROM execution_jobs WHERE state = 'dead_lettered' LIMIT $1) s) AS dead_lettered,
    COALESCE((SELECT GREATEST(extract(epoch FROM statement_timestamp() - created_at), 0) FROM execution_outbox
        WHERE dispatched_at IS NULL ORDER BY created_at, message_id LIMIT 1), 0)::float8 AS outbox_age,
    COALESCE((SELECT GREATEST(extract(epoch FROM statement_timestamp() - eligible_at), 0) FROM execution_jobs
        WHERE state IN ('pending', 'retry_scheduled') ORDER BY eligible_at, job_id LIMIT 1), 0)::float8 AS job_age";

// One statement reads both sides from one snapshot, so a concurrent commit is never a discrepancy.
// The recursive query walks distinct streams through the (stream_id, stream_version) index.
const SWEEP: &str = "WITH RECURSIVE heads (name, position) AS (
        (SELECT stream_id, 1 FROM workload_events WHERE stream_id > $1 ORDER BY stream_id LIMIT 1)
        UNION ALL
        SELECT (SELECT e.stream_id FROM workload_events e WHERE e.stream_id > h.name ORDER BY e.stream_id LIMIT 1),
               h.position + 1
        FROM heads h WHERE h.name IS NOT NULL AND h.position < $2
    ), names AS (
        SELECT name FROM heads WHERE name IS NOT NULL
        UNION
        (SELECT name FROM workload_projection WHERE name > $1 ORDER BY name LIMIT $2)
        ORDER BY name LIMIT $2
    )
    SELECT n.name::text AS name,
           (SELECT max(e.stream_version) FROM workload_events e WHERE e.stream_id = n.name) AS head,
           p.stream_version AS projected
    FROM names n LEFT JOIN workload_projection p ON p.name = n.name ORDER BY n.name";

async fn totals(connection: &mut PgConnection) -> Result<Vec<OperationTotal>, sqlx::Error> {
    let rows: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT operation, outcome, total, last_duration_ms FROM operation_totals ORDER BY operation, outcome",
    )
    .fetch_all(connection)
    .await?;
    let mut totals: Vec<_> = rows
        .into_iter()
        .filter_map(|(operation, outcome, total, duration)| {
            Some(OperationTotal {
                operation: Operation::parse(&operation)?.as_str(),
                outcome: OperationOutcome::parse(&outcome)?.as_str(),
                total: total.cast_unsigned(),
                last_duration: Some(Duration::from_millis(duration.cast_unsigned())),
            })
        })
        .collect();
    // A rule can see the first failure only as an increase from an exported zero.
    for operation in Operation::ALL {
        for outcome in [
            OperationOutcome::Failed,
            OperationOutcome::ReconciliationFailed,
        ] {
            let (operation, outcome) = (operation.as_str(), outcome.as_str());
            let known = totals
                .iter()
                .any(|total| (total.operation, total.outcome) == (operation, outcome));
            if !known {
                totals.push(OperationTotal {
                    operation,
                    outcome,
                    total: 0,
                    last_duration: None,
                });
            }
        }
    }
    Ok(totals)
}

impl Postgres {
    /// Reads one sample in a read-only transaction with a statement timeout.
    pub async fn sample_state(
        &self,
        sweep: &mut ProjectionSweep,
    ) -> Result<StateSample, sqlx::Error> {
        let mut tx = self.pool.begin_with("BEGIN READ ONLY").await?;
        sqlx::query(STATEMENT_TIMEOUT).execute(&mut *tx).await?;
        let queue: QueueRow = sqlx::query_as(QUEUE)
            .bind(COUNT_LIMIT)
            .fetch_one(&mut *tx)
            .await?;
        let rows: Vec<SweepRow> = sqlx::query_as(SWEEP)
            .bind(&sweep.cursor)
            .bind(SWEEP_STREAMS)
            .fetch_all(&mut *tx)
            .await?;
        let operations = totals(&mut tx).await?;
        tx.commit().await?;
        sweep.advance(rows);
        Ok(StateSample {
            outbox_pending: queue.outbox,
            jobs: [
                ("pending", queue.pending),
                ("running", queue.running),
                ("retry_scheduled", queue.retry_scheduled),
                ("dead_lettered", queue.dead_lettered),
            ],
            oldest_age: [("outbox", queue.outbox_age), ("jobs", queue.job_age)],
            discrepancies: sweep.report(),
            operations,
        })
    }

    /// Samples until cancelled. One sample runs at a time and each has a deadline, so an unavailable
    /// database cannot accumulate telemetry requests.
    pub async fn sample_periodically(&self, every: Duration, feed: StateFeed) {
        let mut ticks = interval(every);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut sweep = ProjectionSweep::default();
        loop {
            ticks.tick().await;
            let start = std::time::Instant::now();
            let sample = timeout(SAMPLE_TIMEOUT, self.sample_state(&mut sweep)).await;
            let sample = sample.ok().and_then(Result::ok);
            self.metrics
                .storage("state_sample", start, sample.is_some());
            feed.publish(sample);
        }
    }

    /// Counts a finished administrative command. A failure to count never changes its result, so
    /// these totals can miss an operation and never invent one.
    pub async fn record_operation(
        &self,
        operation: Operation,
        outcomes: &[OperationOutcome],
        start: Instant,
    ) {
        let duration = i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);
        let mut counts: BTreeMap<&str, i64> = BTreeMap::new();
        for outcome in outcomes {
            *counts.entry(outcome.as_str()).or_default() += 1;
        }
        for (outcome, count) in counts {
            let write = sqlx::query(
                "INSERT INTO operation_totals AS t (operation, outcome, total, last_duration_ms)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (operation, outcome) DO UPDATE SET total = t.total + EXCLUDED.total,
                     last_duration_ms = EXCLUDED.last_duration_ms, last_completed_at = clock_timestamp()",
            )
            .bind(operation.as_str())
            .bind(outcome)
            .bind(count)
            .bind(duration)
            .execute(&self.pool);
            if !matches!(timeout(SAMPLE_TIMEOUT, write).await, Ok(Ok(_))) {
                tracing::warn!(
                    operation = operation.as_str(),
                    "administrative operation could not be counted"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(count: i64, projected: impl Fn(i64) -> Option<i64>) -> Vec<SweepRow> {
        (0..count)
            .map(|index| SweepRow {
                name: format!("w{index:05}"),
                head: Some(2),
                projected: projected(index),
            })
            .collect()
    }

    #[test]
    fn a_sweep_reports_nothing_before_it_has_compared_every_stream() {
        let mut sweep = ProjectionSweep::default();
        sweep.advance(rows(SWEEP_STREAMS, |_| Some(2)));
        assert_eq!(sweep.report(), None);
        assert_eq!(sweep.cursor, "w00199");
        sweep.advance(rows(3, |_| Some(2)));
        assert_eq!(
            sweep.report(),
            Some([("missing", 0), ("behind", 0), ("ahead", 0)])
        );
        assert_eq!(sweep.cursor, "");
    }

    #[test]
    fn a_discrepancy_shows_immediately_and_clears_after_a_complete_sweep() {
        let mut sweep = ProjectionSweep::default();
        sweep.advance(rows(SWEEP_STREAMS, |index| match index {
            0 => None,
            1 => Some(1),
            2 => Some(3),
            _ => Some(2),
        }));
        let found = Some([("missing", 1), ("behind", 1), ("ahead", 1)]);
        assert_eq!(sweep.report(), found);
        sweep.advance(Vec::new());
        assert_eq!(sweep.report(), found);
        sweep.advance(rows(1, |_| Some(2)));
        assert_eq!(
            sweep.report(),
            Some([("missing", 0), ("behind", 0), ("ahead", 0)])
        );
    }

    #[test]
    fn a_projection_without_history_is_a_discrepancy() {
        let mut found = Discrepancies::default();
        found.add(None, Some(1));
        found.add(None, None);
        assert_eq!(found.ahead, 1);
    }
}
