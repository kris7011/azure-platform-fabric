use platform_application::{
    evidence::Evidence,
    finops::{
        Attribution, BudgetEntry, BudgetEvaluation, BudgetQuery, BudgetScope, CostGroup, CostQuery,
        CostRecord, CostSummary, Dataset, FinOpsFailure, FinOpsReader, FinOpsStore,
        FinOpsTransaction, Line, LineKind, OwnershipEvent, PlanScope, Run,
    },
    planning::Plan,
};
use platform_domain::{
    Slug,
    finops::{Amount, BillingPeriod},
};
use sqlx::{FromRow, Postgres as Pg, Transaction, types::Json};
use uuid::Uuid;

use super::{
    Postgres,
    events::EventRow,
    evidence::{RecordError, insert_evidence},
};

const BATCH: usize = 500;

pub struct PostgresFinOps(pub(super) Transaction<'static, Pg>);

fn storage(error: sqlx::Error) -> FinOpsFailure {
    FinOpsFailure::storage(error)
}

fn parse_slug(value: String) -> Result<Slug, FinOpsFailure> {
    Slug::parse(value).map_err(FinOpsFailure::storage)
}

impl FinOpsStore for Postgres {
    type Transaction = PostgresFinOps;

    async fn begin_finops(&self) -> Result<Self::Transaction, FinOpsFailure> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await
            .map_err(storage)?;
        sqlx::query("SELECT pg_advisory_xact_lock(742081303, 0)")
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        Ok(PostgresFinOps(tx))
    }
}

#[derive(FromRow)]
struct CostRow {
    record_id: String,
    record_digest: String,
    usage_start: String,
    usage_end: String,
    tenant_id: Uuid,
    subscription_id: Uuid,
    environment: String,
    resource_group: String,
    resource_id: String,
    service_category: String,
    charge_category: String,
    amount_micros: i64,
    allocation_tag: Option<String>,
    shared_pool: Option<String>,
}

impl CostRow {
    fn decode(self, group: CostGroup) -> Result<CostRecord, FinOpsFailure> {
        let attribution = match (self.allocation_tag, self.shared_pool) {
            (Some(tag), _) => Attribution::Direct(tag.parse()?),
            (None, Some(pool)) => Attribution::Shared(parse_slug(pool)?),
            (None, None) => Attribution::Untagged,
        };
        let record = CostRecord {
            record_id: parse_slug(self.record_id)?,
            record_digest: self.record_digest,
            usage_start: self.usage_start.parse()?,
            usage_end: self.usage_end.parse()?,
            group,
            tenant_id: self.tenant_id,
            subscription_id: self.subscription_id,
            environment: self.environment,
            resource_group: self.resource_group,
            resource_id: self.resource_id,
            service_category: self.service_category,
            charge_category: self.charge_category,
            amount: Amount::from_micros(self.amount_micros),
            attribution,
        };
        // A row changed outside the importer no longer reproduces its digest.
        if record.digest()? == record.record_digest {
            Ok(record)
        } else {
            Err(FinOpsFailure::Evidence)
        }
    }
}

#[derive(FromRow)]
struct RunRow {
    run_id: Uuid,
    policy_digest: String,
    policy_version: i32,
    input_digest: String,
    source_micros: i64,
    allocated_micros: i64,
    unallocated_micros: i64,
    created_at_ms: i64,
}

#[derive(FromRow)]
struct LineRow {
    record_id: String,
    kind: String,
    workload: Option<String>,
    team: Option<String>,
    environment: Option<String>,
    subscription_id: Uuid,
    amount_micros: i64,
    ownership_event_id: Option<Uuid>,
    reason: String,
}

impl LineRow {
    fn decode(self) -> Result<Line, FinOpsFailure> {
        Ok(Line {
            record_id: self.record_id,
            kind: LineKind::parse(&self.kind).ok_or(FinOpsFailure::Evidence)?,
            workload: self.workload,
            team: self.team,
            environment: self.environment,
            subscription_id: self.subscription_id,
            amount_micros: self.amount_micros,
            ownership_event_id: self.ownership_event_id,
            reason: self.reason,
        })
    }
}

impl FinOpsTransaction for PostgresFinOps {
    async fn now(&mut self) -> Result<i64, FinOpsFailure> {
        sqlx::query_scalar("SELECT floor(EXTRACT(EPOCH FROM clock_timestamp()) * 1000)::bigint")
            .fetch_one(&mut *self.0)
            .await
            .map_err(storage)
    }

    async fn dataset_digest(&mut self, id: &Slug) -> Result<Option<String>, FinOpsFailure> {
        sqlx::query_scalar("SELECT dataset_digest FROM cost_datasets WHERE dataset_id = $1")
            .bind(id.as_str())
            .fetch_optional(&mut *self.0)
            .await
            .map_err(storage)
    }

    async fn insert_dataset(&mut self, dataset: &Dataset) -> Result<usize, FinOpsFailure> {
        let now = self.now().await?;
        sqlx::query(
            "INSERT INTO cost_datasets (dataset_id, dataset_digest, provenance, basis, record_count, imported_at_ms)
             VALUES ($1, $2, 'synthetic_fixture', $3, $4, $5)",
        )
        .bind(dataset.id.as_str())
        .bind(&dataset.digest)
        .bind(dataset.basis.as_str())
        .bind(i32::try_from(dataset.records.len()).map_err(FinOpsFailure::storage)?)
        .bind(now)
        .execute(&mut *self.0)
        .await
        .map_err(storage)?;
        let mut inserted = 0;
        for record in &dataset.records {
            let (tag, pool) = record.attribution.columns();
            let result = sqlx::query(
                "INSERT INTO cost_records (record_id, dataset_id, record_digest, usage_start, usage_end,
                     billing_period, tenant_id, subscription_id, environment, resource_group, resource_id,
                     service_category, charge_category, currency, basis, amount_micros, allocation_tag, shared_pool)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)
                 ON CONFLICT (record_id) DO NOTHING",
            )
            .bind(record.record_id.as_str())
            .bind(dataset.id.as_str())
            .bind(&record.record_digest)
            .bind(record.usage_start.to_string())
            .bind(record.usage_end.to_string())
            .bind(record.group.period.to_string())
            .bind(record.tenant_id)
            .bind(record.subscription_id)
            .bind(&record.environment)
            .bind(&record.resource_group)
            .bind(&record.resource_id)
            .bind(&record.service_category)
            .bind(&record.charge_category)
            .bind(record.group.currency.as_str())
            .bind(record.group.basis.as_str())
            .bind(record.amount.micros())
            .bind(tag)
            .bind(pool)
            .execute(&mut *self.0)
            .await
            .map_err(storage)?;
            if result.rows_affected() == 1 {
                inserted += 1;
                continue;
            }
            let same: bool = sqlx::query_scalar(
                "SELECT record_digest = $2 FROM cost_records WHERE record_id = $1",
            )
            .bind(record.record_id.as_str())
            .bind(&record.record_digest)
            .fetch_one(&mut *self.0)
            .await
            .map_err(storage)?;
            if !same {
                return Err(FinOpsFailure::RecordConflict);
            }
        }
        Ok(inserted)
    }

    async fn groups(&mut self, period: BillingPeriod) -> Result<Vec<CostGroup>, FinOpsFailure> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT DISTINCT currency, basis FROM cost_records WHERE billing_period = $1 ORDER BY currency, basis",
        )
        .bind(period.to_string())
        .fetch_all(&mut *self.0)
        .await
        .map_err(storage)?;
        rows.into_iter()
            .map(|(currency, basis)| {
                Ok(CostGroup {
                    period,
                    currency: currency.parse()?,
                    basis: basis.parse()?,
                })
            })
            .collect()
    }

    async fn cost_records(&mut self, group: CostGroup) -> Result<Vec<CostRecord>, FinOpsFailure> {
        sqlx::query_as::<_, CostRow>(
            "SELECT * FROM cost_records WHERE billing_period = $1 AND currency = $2 AND basis = $3 ORDER BY record_id",
        )
        .bind(group.period.to_string())
        .bind(group.currency.as_str())
        .bind(group.basis.as_str())
        .fetch_all(&mut *self.0)
        .await
        .map_err(storage)?
        .into_iter()
        .map(|row| row.decode(group))
        .collect()
    }

    async fn ownership(&mut self, workload: &Slug) -> Result<Vec<OwnershipEvent>, FinOpsFailure> {
        sqlx::query_as::<_, EventRow>(
            "SELECT * FROM workload_events WHERE stream_id = $1 ORDER BY stream_version",
        )
        .bind(workload.as_str())
        .fetch_all(&mut *self.0)
        .await
        .map_err(storage)?
        .into_iter()
        .map(|row| {
            let record = row.decode().map_err(FinOpsFailure::storage)?;
            Ok(OwnershipEvent {
                event_id: record.event_id,
                at_ms: record.timestamp_unix_ms,
                owner: record.event.owner().clone(),
                environment: record.event.environment(),
            })
        })
        .collect()
    }

    async fn plan_scopes(&mut self, workload: &Slug) -> Result<Vec<PlanScope>, FinOpsFailure> {
        let plans: Vec<Json<Plan>> = sqlx::query_scalar(
            "SELECT p.record FROM azure_infrastructure_plans p JOIN workload_events e ON e.event_id = p.source_event_id
             WHERE e.stream_id = $1",
        )
        .bind(workload.as_str())
        .fetch_all(&mut *self.0)
        .await
        .map_err(storage)?;
        Ok(plans
            .into_iter()
            .map(|Json(plan)| PlanScope {
                scope: plan.content.deployment_scope,
                cost_allocation: plan.content.cost_allocation,
                created_at_ms: plan.created_at_ms,
            })
            .collect())
    }

    async fn latest_run(&mut self, group: CostGroup) -> Result<Option<Run>, FinOpsFailure> {
        let row: Option<RunRow> = sqlx::query_as(
            "SELECT * FROM cost_allocation_runs WHERE billing_period = $1 AND currency = $2 AND basis = $3
             ORDER BY sequence DESC LIMIT 1",
        )
        .bind(group.period.to_string())
        .bind(group.currency.as_str())
        .bind(group.basis.as_str())
        .fetch_optional(&mut *self.0)
        .await
        .map_err(storage)?;
        let Some(row) = row else { return Ok(None) };
        let lines = sqlx::query_as::<_, LineRow>(
            "SELECT * FROM cost_allocation_lines WHERE run_id = $1 ORDER BY line_number",
        )
        .bind(row.run_id)
        .fetch_all(&mut *self.0)
        .await
        .map_err(storage)?
        .into_iter()
        .map(LineRow::decode)
        .collect::<Result<_, _>>()?;
        Ok(Some(Run {
            id: row.run_id,
            group,
            policy_digest: row.policy_digest,
            policy_version: row.policy_version,
            input_digest: row.input_digest,
            created_at_ms: row.created_at_ms,
            source_total: Amount::from_micros(row.source_micros),
            allocated_total: Amount::from_micros(row.allocated_micros),
            unallocated_total: Amount::from_micros(row.unallocated_micros),
            lines,
        }))
    }

    async fn insert_run(&mut self, run: &Run) -> Result<(), FinOpsFailure> {
        sqlx::query(
            "INSERT INTO cost_allocation_runs (run_id, billing_period, currency, basis, policy_digest, policy_version,
                 input_digest, source_micros, allocated_micros, unallocated_micros, created_at_ms)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(run.id)
        .bind(run.group.period.to_string())
        .bind(run.group.currency.as_str())
        .bind(run.group.basis.as_str())
        .bind(&run.policy_digest)
        .bind(run.policy_version)
        .bind(&run.input_digest)
        .bind(run.source_total.micros())
        .bind(run.allocated_total.micros())
        .bind(run.unallocated_total.micros())
        .bind(run.created_at_ms)
        .execute(&mut *self.0)
        .await
        .map_err(storage)?;
        for (index, batch) in run.lines.chunks(BATCH).enumerate() {
            let offset = i32::try_from(index * BATCH).map_err(FinOpsFailure::storage)?;
            let column =
                |value: fn(&Line) -> Option<String>| batch.iter().map(value).collect::<Vec<_>>();
            sqlx::query(
                "INSERT INTO cost_allocation_lines (run_id, line_number, record_id, kind, workload, team, environment,
                     subscription_id, amount_micros, ownership_event_id, reason)
                 SELECT $1, $2 + ordinality::integer, record_id, kind, workload, team, environment, subscription_id,
                        amount_micros, ownership_event_id, reason
                 FROM UNNEST($3::text[], $4::text[], $5::text[], $6::text[], $7::text[], $8::uuid[], $9::bigint[],
                             $10::uuid[], $11::text[]) WITH ORDINALITY
                      AS line (record_id, kind, workload, team, environment, subscription_id, amount_micros,
                               ownership_event_id, reason, ordinality)",
            )
            .bind(run.id)
            .bind(offset)
            .bind(column(|line| Some(line.record_id.clone())))
            .bind(column(|line| Some(line.kind.as_str().into())))
            .bind(column(|line| line.workload.clone()))
            .bind(column(|line| line.team.clone()))
            .bind(column(|line| line.environment.clone()))
            .bind(batch.iter().map(|line| line.subscription_id).collect::<Vec<_>>())
            .bind(batch.iter().map(|line| line.amount_micros).collect::<Vec<_>>())
            .bind(batch.iter().map(|line| line.ownership_event_id).collect::<Vec<_>>())
            .bind(column(|line| Some(line.reason.clone())))
            .execute(&mut *self.0)
            .await
            .map_err(storage)?;
        }
        Ok(())
    }

    async fn budget_digest(
        &mut self,
        id: &Slug,
        version: i32,
    ) -> Result<Option<String>, FinOpsFailure> {
        sqlx::query_scalar(
            "SELECT budget_digest FROM budget_definitions WHERE budget_id = $1 AND version = $2",
        )
        .bind(id.as_str())
        .bind(version)
        .fetch_optional(&mut *self.0)
        .await
        .map_err(storage)
    }

    async fn insert_budget(
        &mut self,
        id: &Slug,
        version: i32,
        digest: &str,
        document: &str,
    ) -> Result<(), FinOpsFailure> {
        sqlx::query(
            "INSERT INTO budget_definitions (budget_id, version, budget_digest, document) VALUES ($1, $2, $3, $4)",
        )
        .bind(id.as_str())
        .bind(version)
        .bind(digest)
        .bind(document)
        .execute(&mut *self.0)
        .await
        .map_err(storage)?;
        Ok(())
    }

    async fn latest_budget_evaluation(
        &mut self,
        id: &Slug,
    ) -> Result<Option<BudgetEvaluation>, FinOpsFailure> {
        let record: Option<Json<BudgetEvaluation>> = sqlx::query_scalar(
            "SELECT record FROM budget_evaluations WHERE budget_id = $1 ORDER BY sequence DESC LIMIT 1",
        )
        .bind(id.as_str())
        .fetch_optional(&mut *self.0)
        .await
        .map_err(storage)?;
        Ok(record.map(|Json(evaluation)| evaluation))
    }

    async fn insert_budget_evaluation(
        &mut self,
        evaluation: &BudgetEvaluation,
    ) -> Result<(), FinOpsFailure> {
        let workload = match &evaluation.scope {
            BudgetScope::Workload(name) => Some(name),
            _ => None,
        };
        sqlx::query(
            "INSERT INTO budget_evaluations (evaluation_id, budget_id, budget_version, workload, team, record)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(evaluation.id)
        .bind(&evaluation.budget_id)
        .bind(evaluation.budget_version)
        .bind(workload)
        .bind(&evaluation.team)
        .bind(Json(evaluation))
        .execute(&mut *self.0)
        .await
        .map_err(storage)?;
        Ok(())
    }

    async fn record(&mut self, evidence: &Evidence) -> Result<(), FinOpsFailure> {
        insert_evidence(&mut self.0, evidence)
            .await
            .map_err(|error| match error {
                RecordError::Conflict => FinOpsFailure::Evidence,
                RecordError::Storage(error) => storage(error),
            })
    }

    async fn commit(self) -> Result<(), FinOpsFailure> {
        self.0.commit().await.map_err(storage)
    }
}

#[derive(FromRow)]
struct SummaryRow {
    run_id: Uuid,
    input_digest: String,
    currency: String,
    basis: String,
    workload: Option<String>,
    team: Option<String>,
    environment: Option<String>,
    kind: String,
    amount: i64,
}

impl FinOpsReader for Postgres {
    async fn cost_summary(&self, query: CostQuery<'_>) -> Result<Vec<CostSummary>, FinOpsFailure> {
        let rows: Vec<SummaryRow> = sqlx::query_as(
            "WITH latest AS (
                 SELECT DISTINCT ON (currency, basis) run_id, input_digest, currency, basis
                 FROM cost_allocation_runs WHERE billing_period = $1 ORDER BY currency, basis, sequence DESC
             )
             SELECT r.run_id, r.input_digest, r.currency, r.basis, l.workload::text, l.team::text, l.environment,
                    l.kind, sum(l.amount_micros)::bigint AS amount
             FROM latest r JOIN cost_allocation_lines l USING (run_id)
             WHERE ($2::text IS NULL OR l.workload = $2) AND ($3::text[] IS NULL OR l.team = ANY($3))
             GROUP BY r.run_id, r.input_digest, r.currency, r.basis, l.workload, l.team, l.environment, l.kind
             ORDER BY r.currency, r.basis, l.workload NULLS LAST, l.team, l.environment, l.kind
             OFFSET $4 LIMIT $5",
        )
        .bind(query.period.to_string())
        .bind(query.workload)
        .bind(query.teams)
        .bind(query.after)
        .bind(query.limit)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        Ok(rows
            .into_iter()
            .map(|row| CostSummary {
                run_id: row.run_id,
                input_digest: row.input_digest,
                currency: row.currency,
                basis: row.basis,
                workload: row.workload,
                team: row.team,
                environment: row.environment,
                kind: row.kind,
                amount: Amount::from_micros(row.amount).to_string(),
                source_class: "synthetic_fixture",
            })
            .collect())
    }

    async fn budget_evaluations(
        &self,
        query: BudgetQuery<'_>,
        after: i64,
        limit: i64,
    ) -> Result<Vec<BudgetEntry>, FinOpsFailure> {
        let (workload, teams) = match query {
            BudgetQuery::Workload(name, teams) => (Some(name), Some(teams.to_vec())),
            BudgetQuery::Team(team) => (None, Some(vec![team.to_owned()])),
            BudgetQuery::All => (None, None),
        };
        let rows: Vec<(i64, Json<BudgetEvaluation>)> = sqlx::query_as(
            "SELECT sequence, record FROM budget_evaluations
             WHERE sequence > $1 AND ($2::text IS NULL OR workload = $2) AND ($3::text[] IS NULL OR team = ANY($3))
             ORDER BY sequence LIMIT $4",
        )
        .bind(after)
        .bind(workload)
        .bind(teams)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        Ok(rows
            .into_iter()
            .map(|(sequence, Json(evaluation))| BudgetEntry {
                sequence,
                evaluation,
            })
            .collect())
    }
}
