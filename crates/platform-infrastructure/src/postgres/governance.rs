use platform_application::{
    access::PrincipalId,
    evidence::{Evidence, EvidenceKind, EvidenceSource},
    governance::{
        Bundle, Decided, EVALUATOR_VERSION, Evaluation, EvaluationEntry, ExceptionEntry,
        ExceptionRecord, GovernanceReader, GovernanceTransaction, Page, PolicyException,
    },
    planning::PlanError,
};
use platform_domain::governance::Review;
use serde_json::json;
use sqlx::{FromRow, types::Json};
use uuid::Uuid;

use super::{
    Postgres,
    evidence::{collect, insert_evidence},
    planning::PostgresPlanning,
};

const NOW: &str = "SELECT floor(EXTRACT(EPOCH FROM clock_timestamp()) * 1000)::bigint";

#[derive(FromRow)]
struct ExceptionRow {
    sequence: i64,
    record: Json<PolicyException>,
    approved: Option<bool>,
    reviewer_tenant: Option<Uuid>,
    reviewer_object: Option<Uuid>,
    review_reason: Option<String>,
    reviewed_at_ms: Option<i64>,
    review_correlation: Option<Uuid>,
    revoker_tenant: Option<Uuid>,
    revoker_object: Option<Uuid>,
    revocation_reason: Option<String>,
    revoked_at_ms: Option<i64>,
    revocation_correlation: Option<Uuid>,
}

fn decided(
    tenant: Option<Uuid>,
    object: Option<Uuid>,
    reason: Option<String>,
    at: Option<i64>,
    correlation: Option<Uuid>,
) -> Option<Decided> {
    Some(Decided {
        actor: PrincipalId {
            tenant_id: tenant?,
            object_id: object?,
        },
        reason: reason?,
        decided_at_ms: at?,
        correlation_id: correlation?,
    })
}

impl ExceptionRow {
    fn decode(self) -> ExceptionRecord {
        let review = decided(
            self.reviewer_tenant,
            self.reviewer_object,
            self.review_reason,
            self.reviewed_at_ms,
            self.review_correlation,
        );
        let outcome = self.approved.map(|approved| {
            if approved {
                Review::Approved
            } else {
                Review::Rejected
            }
        });
        ExceptionRecord {
            request: self.record.0,
            review: outcome.zip(review),
            revocation: decided(
                self.revoker_tenant,
                self.revoker_object,
                self.revocation_reason,
                self.revoked_at_ms,
                self.revocation_correlation,
            ),
        }
    }
}

impl GovernanceTransaction for PostgresPlanning {
    async fn enforced_policy(&mut self) -> Result<Option<String>, PlanError> {
        // Activation takes the same lock exclusively, so a policy cannot change under a decision.
        sqlx::query("SELECT pg_advisory_xact_lock_shared(742081302, 0)")
            .execute(&mut *self.tx)
            .await
            .map_err(PlanError::storage)?;
        sqlx::query_scalar("SELECT policy_digest FROM policy_enforcement")
            .fetch_optional(&mut *self.tx)
            .await
            .map_err(PlanError::storage)
    }

    async fn evaluation(&mut self, id: Uuid) -> Result<Option<Evaluation>, PlanError> {
        let record: Option<Json<Evaluation>> = sqlx::query_scalar(
            "SELECT record FROM policy_evaluations WHERE evaluation_id = $1 AND workload = $2",
        )
        .bind(id)
        .bind(self.workload.as_str())
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?;
        Ok(record.map(|Json(evaluation)| evaluation))
    }

    async fn insert_evaluation(&mut self, evaluation: &Evaluation) -> Result<(), PlanError> {
        sqlx::query(
            "INSERT INTO policy_evaluations (evaluation_id, plan_id, policy_digest, workload, owner, record)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(evaluation.id)
        .bind(&evaluation.plan_id)
        .bind(&evaluation.policy_digest)
        .bind(&evaluation.workload)
        .bind(&evaluation.owner)
        .bind(Json(evaluation))
        .execute(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?;
        Ok(())
    }

    async fn exceptions(&mut self, plan_id: &str) -> Result<Vec<ExceptionRecord>, PlanError> {
        let rows = sqlx::query_as::<_, ExceptionRow>(
            "SELECT * FROM policy_exception_status WHERE plan_id = $1 AND workload = $2 ORDER BY sequence")
            .bind(plan_id)
            .bind(self.workload.as_str())
            .fetch_all(&mut *self.tx)
            .await
            .map_err(PlanError::storage)?;
        Ok(rows.into_iter().map(ExceptionRow::decode).collect())
    }

    async fn exception(&mut self, id: Uuid) -> Result<Option<ExceptionRecord>, PlanError> {
        let row = sqlx::query_as::<_, ExceptionRow>(
            "SELECT * FROM policy_exception_status WHERE exception_id = $1 AND workload = $2",
        )
        .bind(id)
        .bind(self.workload.as_str())
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?;
        Ok(row.map(ExceptionRow::decode))
    }

    async fn insert_exception(&mut self, exception: &PolicyException) -> Result<(), PlanError> {
        sqlx::query(
            "INSERT INTO policy_exceptions (exception_id, evaluation_id, plan_id, workload, owner,
                 requester_tenant, requester_object, expires_at_ms, record)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(exception.id)
        .bind(exception.evaluation_id)
        .bind(&exception.plan_id)
        .bind(&exception.workload)
        .bind(&exception.owner)
        .bind(exception.requested_by.tenant_id)
        .bind(exception.requested_by.object_id)
        .bind(exception.expires_at_ms)
        .bind(Json(exception))
        .execute(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?;
        Ok(())
    }

    async fn insert_review(
        &mut self,
        id: Uuid,
        approved: bool,
        decided: &Decided,
    ) -> Result<(), PlanError> {
        sqlx::query(
            "INSERT INTO policy_exception_reviews (exception_id, requester_tenant, requester_object, approved,
                 reviewer_tenant, reviewer_object, reason, decided_at_ms, correlation_id)
             SELECT exception_id, requester_tenant, requester_object, $2, $3, $4, $5, $6, $7
             FROM policy_exceptions WHERE exception_id = $1",
        )
        .bind(id)
        .bind(approved)
        .bind(decided.actor.tenant_id)
        .bind(decided.actor.object_id)
        .bind(&decided.reason)
        .bind(decided.decided_at_ms)
        .bind(decided.correlation_id)
        .execute(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?;
        Ok(())
    }

    async fn insert_revocation(&mut self, id: Uuid, decided: &Decided) -> Result<(), PlanError> {
        sqlx::query(
            "INSERT INTO policy_exception_revocations (exception_id, actor_tenant, actor_object, reason,
                 decided_at_ms, correlation_id)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(id)
        .bind(decided.actor.tenant_id)
        .bind(decided.actor.object_id)
        .bind(&decided.reason)
        .bind(decided.decided_at_ms)
        .bind(decided.correlation_id)
        .execute(&mut *self.tx)
        .await
        .map_err(PlanError::storage)?;
        Ok(())
    }

    async fn record(&mut self, evidence: &Evidence) -> Result<(), PlanError> {
        let recorded = insert_evidence(&mut self.tx, evidence).await;
        if let Err(error) = &recorded {
            self.metrics.evidence_failure(error.reason());
        }
        Ok(recorded?)
    }

    async fn collect_evidence(&mut self) -> Result<(), PlanError> {
        let workload = self.workload.clone();
        let collected = collect(&mut self.tx, &workload).await;
        if let Err(error) = &collected {
            let conflict = matches!(error, PlanError::EvidenceIntegrity);
            let reason = if conflict { "conflict" } else { "storage" };
            self.metrics.evidence_failure(reason);
        }
        collected
    }
}

impl GovernanceReader for Postgres {
    async fn evaluations(
        &self,
        workload: &str,
        teams: &[String],
        page: Page,
    ) -> Result<Vec<EvaluationEntry>, PlanError> {
        let rows: Vec<(i64, Json<Evaluation>)> = sqlx::query_as(
            "SELECT sequence, record FROM policy_evaluations
             WHERE workload = $1 AND owner = ANY($2) AND sequence > $3 ORDER BY sequence LIMIT $4",
        )
        .bind(workload)
        .bind(teams)
        .bind(page.after)
        .bind(page.size.with_lookahead())
        .fetch_all(&self.pool)
        .await
        .map_err(PlanError::storage)?;
        rows.into_iter()
            .map(|(sequence, Json(evaluation))| {
                evaluation.verify()?;
                Ok(EvaluationEntry {
                    sequence,
                    evaluation,
                })
            })
            .collect()
    }

    async fn exception_page(
        &self,
        workload: &str,
        teams: &[String],
        page: Page,
    ) -> Result<Vec<ExceptionEntry>, PlanError> {
        let now: i64 = sqlx::query_scalar(NOW)
            .fetch_one(&self.pool)
            .await
            .map_err(PlanError::storage)?;
        let rows = sqlx::query_as::<_, ExceptionRow>(
            "SELECT * FROM policy_exception_status WHERE workload = $1 AND owner = ANY($2) AND sequence > $3
             ORDER BY sequence LIMIT $4")
            .bind(workload)
            .bind(teams)
            .bind(page.after)
            .bind(page.size.with_lookahead())
            .fetch_all(&self.pool)
            .await
            .map_err(PlanError::storage)?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let sequence = row.sequence;
                let record = row.decode();
                let status = record.status(now);
                ExceptionEntry {
                    sequence,
                    record,
                    status,
                }
            })
            .collect())
    }
}

impl Postgres {
    /// Registers and activates a bundle for every instance on this database. Versions only increase,
    /// so an older configuration cannot silently replace a newer policy.
    pub async fn activate_policy(
        &self,
        bundle: &Bundle,
        correlation_id: Uuid,
    ) -> Result<(), PlanError> {
        let mut tx = self.pool.begin().await.map_err(PlanError::storage)?;
        sqlx::query("SELECT pg_advisory_xact_lock(742081302, 0)")
            .execute(&mut *tx)
            .await
            .map_err(PlanError::storage)?;
        let current: Option<(String, String, i32)> = sqlx::query_as(
            "SELECT b.policy_digest, b.policy_name, b.policy_version
             FROM policy_enforcement e JOIN policy_bundles b USING (policy_digest)",
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(PlanError::storage)?;
        if let Some((digest, name, version)) = &current {
            if digest == bundle.digest() {
                return Ok(());
            }
            if name != bundle.name() || *version >= bundle.version() {
                return Err(PlanError::PolicyChanged);
            }
        }
        let now: i64 = sqlx::query_scalar(NOW)
            .fetch_one(&mut *tx)
            .await
            .map_err(PlanError::storage)?;
        sqlx::query(
            "INSERT INTO policy_bundles (policy_digest, policy_name, policy_version, evaluator_version, document,
                 registered_at_ms)
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (policy_digest) DO NOTHING",
        )
        .bind(bundle.digest())
        .bind(bundle.name())
        .bind(bundle.version())
        .bind(EVALUATOR_VERSION.cast_signed())
        .bind(bundle.canonical_json()?)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(PlanError::storage)?;
        sqlx::query(
            "INSERT INTO policy_enforcement (policy_digest, activated_at_ms) VALUES ($1, $2)
             ON CONFLICT (singleton) DO UPDATE SET policy_digest = EXCLUDED.policy_digest,
                                                   activated_at_ms = EXCLUDED.activated_at_ms",
        )
        .bind(bundle.digest())
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(PlanError::storage)?;
        let source = EvidenceSource {
            kind: EvidenceKind::PolicyBundleActivated,
            source_id: bundle.digest().into(),
            workload: None,
            team: None,
            stream_version: None,
            actor: None,
            occurred_at_ms: now,
            correlation_id: Some(correlation_id),
        };
        let content = json!({
            "policy_digest": bundle.digest(), "policy_name": bundle.name(),
            "policy_version": bundle.version(), "evaluator_version": EVALUATOR_VERSION,
            "replaces": current.map(|(digest, ..)| digest),
        });
        let evidence = Evidence::seal(source, &content).map_err(PlanError::storage)?;
        insert_evidence(&mut tx, &evidence).await?;
        tx.commit().await.map_err(PlanError::storage)
    }
}
