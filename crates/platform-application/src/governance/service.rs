use platform_domain::{
    Slug,
    governance::{Decision, ExceptionError, ExceptionStatus, Rule},
};
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

use super::{
    Clearance, Decided, EVALUATION_SCHEMA, EVALUATOR_VERSION, Evaluation, ExceptionRecord,
    ExceptionRequest, GovernanceTransaction as _, Governor, OutcomeName, PolicyException,
    exceptions::reason,
};
use crate::{
    access::Permission,
    evidence::{Evidence, EvidenceKind, EvidenceSource, SourceClass},
    planning::{Caller, Plan, PlanError, Planning, PlanningStore, PlanningTransaction, load},
};

/// Seals evidence about one plan with the plan's recorded owner.
pub(crate) fn plan_evidence(
    caller: Caller<'_>,
    plan: &Plan,
    kind: EvidenceKind,
    source_id: String,
    occurred_at_ms: i64,
    content: &impl Serialize,
) -> Result<Evidence, PlanError> {
    let source = EvidenceSource {
        kind,
        source_id,
        workload: Some(plan.content.workload.clone()),
        team: Some(plan.content.owner.clone()),
        stream_version: Some(plan.content.stream_version),
        actor: Some(caller.principal.id),
        occurred_at_ms,
        correlation_id: Some(caller.correlation_id),
    };
    Evidence::seal(source, content).map_err(PlanError::storage)
}

impl From<ExceptionError> for PlanError {
    fn from(error: ExceptionError) -> Self {
        match error {
            ExceptionError::AlreadyDecided => Self::ExceptionDecided,
            ExceptionError::NotActive | ExceptionError::Expired => Self::ExceptionInactive,
        }
    }
}

impl<S: PlanningStore> Planning<S> {
    /// Returns the governor when enforcement applies. A policy activated in the database can never
    /// be skipped by an instance that runs without it or with a different bundle.
    pub(crate) async fn enforcement(
        &self,
        tx: &mut S::Transaction,
    ) -> Result<Option<&Governor>, PlanError> {
        match (tx.enforced_policy().await?, &self.governor) {
            (None, None) => Ok(None),
            (Some(digest), Some(governor)) if digest == governor.bundle().digest() => {
                Ok(Some(governor))
            }
            (Some(_), Some(_)) => Err(PlanError::PolicyChanged),
            (Some(_), None) => Err(PlanError::GovernanceRequired),
            (None, Some(_)) => Err(PlanError::GovernanceDisabled),
        }
    }

    async fn required(&self, tx: &mut S::Transaction) -> Result<&Governor, PlanError> {
        self.enforcement(tx)
            .await?
            .ok_or(PlanError::GovernanceDisabled)
    }

    pub(crate) async fn clearance(
        &self,
        tx: &mut S::Transaction,
        plan: &Plan,
        evaluation_id: Option<Uuid>,
    ) -> Result<Option<Clearance>, PlanError> {
        match (self.enforcement(tx).await?, evaluation_id) {
            (None, None) => Ok(None),
            // Governed evidence has no meaning to an ungoverned instance.
            (None, Some(_)) | (Some(_), None) => Err(PlanError::GovernanceRequired),
            (Some(governor), Some(id)) => {
                governor.clear(tx, &self.planner, plan, id).await.map(Some)
            }
        }
    }

    pub async fn evaluate(
        &self,
        name: &Slug,
        caller: Caller<'_>,
        plan_id: &str,
    ) -> Result<Evaluation, PlanError> {
        let mut tx = self.store.begin_plan(name).await?;
        let plan = load(
            &mut tx,
            caller.principal,
            Permission::PolicyEvaluator,
            plan_id,
        )
        .await?;
        let governor = self.required(&mut tx).await?;
        self.verify_plan(&mut tx, &plan).await?;
        let exceptions = tx.exceptions(&plan.id).await?;
        let now = tx.now().await?;
        let judgement = governor.judge(&self.planner, &plan, &exceptions, now)?;
        let bundle = governor.bundle();
        let content = &plan.content;
        let evaluation = Evaluation {
            schema: EVALUATION_SCHEMA.into(),
            id: Uuid::new_v4(),
            workload: content.workload.clone(),
            owner: content.owner.clone(),
            stream_version: content.stream_version,
            event_id: content.event_id,
            plan_id: plan.id.clone(),
            plan_digest: plan.plan_digest.clone(),
            tenant_id: content.tenant_id,
            subscription_id: content.subscription_id,
            deployment_scope: content.deployment_scope.clone(),
            template_digest: content.template_digest.clone(),
            parameter_digest: content.parameter_digest.clone(),
            policy_name: bundle.name().into(),
            policy_version: bundle.version(),
            policy_digest: bundle.digest().into(),
            evaluator_version: EVALUATOR_VERSION,
            evaluated_at_ms: now,
            evaluated_by: caller.principal.id,
            correlation_id: caller.correlation_id,
            provenance: SourceClass::OfflineEvaluation,
            decision: judgement.decision,
            findings: judgement.findings,
            artifact_findings_digest: judgement.artifact_digest,
            evaluation_digest: String::new(),
        }
        .seal()?;
        tx.insert_evaluation(&evaluation).await?;
        tx.collect_evidence().await?;
        let summary = json!({
            "evaluation_digest": evaluation.evaluation_digest, "plan_id": plan.id,
            "policy_digest": evaluation.policy_digest, "policy_version": evaluation.policy_version,
            "decision": evaluation.decision,
            "artifact_findings_digest": evaluation.artifact_findings_digest,
        });
        let evidence = plan_evidence(
            caller,
            &plan,
            EvidenceKind::PolicyEvaluation,
            evaluation.id.to_string(),
            now,
            &summary,
        )?;
        tx.record(&evidence).await?;
        tx.commit().await?;
        Ok(evaluation)
    }

    pub async fn evaluation(
        &self,
        name: &Slug,
        caller: Caller<'_>,
        id: Uuid,
    ) -> Result<Evaluation, PlanError> {
        let mut tx = self.store.begin_plan(name).await?;
        self.authorize_head(&mut tx, caller, Permission::GovernanceReader)
            .await?;
        let evaluation = tx.evaluation(id).await?.ok_or(PlanError::NotFound)?;
        owned(caller, Permission::GovernanceReader, &evaluation.owner)?;
        evaluation.verify()?;
        tx.commit().await?;
        Ok(evaluation)
    }

    pub async fn request_exception(
        &self,
        name: &Slug,
        caller: Caller<'_>,
        request: ExceptionRequest,
    ) -> Result<PolicyException, PlanError> {
        let justification = reason(&request.justification)?;
        let rule: Rule = request
            .rule
            .parse()
            .map_err(|_| PlanError::InvalidRequest)?;
        let permission = Permission::ExceptionRequester;
        let mut tx = self.store.begin_plan(name).await?;
        let plan = load(&mut tx, caller.principal, permission, &request.plan_id).await?;
        if !caller.principal.delegated {
            return Err(PlanError::Forbidden);
        }
        let governor = self.required(&mut tx).await?;
        self.verify_plan(&mut tx, &plan).await?;
        let bundle = governor.bundle();
        if !(1..=bundle.max_exception_seconds()).contains(&request.ttl_seconds) {
            return Err(PlanError::InvalidRequest);
        }
        if !rule.exemptable() {
            return Err(PlanError::NotExemptable);
        }
        let evaluation = tx
            .evaluation(request.evaluation_id)
            .await?
            .ok_or(PlanError::NotFound)?;
        evaluation.verify()?;
        if evaluation.plan_id != plan.id || evaluation.plan_digest != plan.plan_digest {
            return Err(PlanError::Mismatch);
        }
        if evaluation.policy_digest != bundle.digest() {
            return Err(PlanError::PolicyChanged);
        }
        let finding = evaluation
            .findings
            .iter()
            .find(|finding| {
                finding.rule == rule.as_str()
                    && finding.resource == request.resource
                    && finding.outcome == OutcomeName::NonCompliant
            })
            .ok_or(PlanError::Mismatch)?;
        let now = tx.now().await?;
        let duplicate = tx.exceptions(&plan.id).await?.iter().any(|existing| {
            matches!(
                existing.status(now),
                ExceptionStatus::Requested | ExceptionStatus::Active
            ) && existing.request.covers(&plan, finding, bundle)
        });
        if duplicate {
            return Err(PlanError::ExceptionExists);
        }
        let content = &plan.content;
        let exception = PolicyException {
            id: Uuid::new_v4(),
            requested_by: caller.principal.id,
            workload: content.workload.clone(),
            owner: content.owner.clone(),
            stream_version: content.stream_version,
            plan_id: plan.id.clone(),
            plan_digest: plan.plan_digest.clone(),
            evaluation_id: evaluation.id,
            rule: finding.rule.clone(),
            rule_version: finding.rule_version.clone(),
            policy_name: bundle.name().into(),
            policy_version: bundle.version(),
            policy_digest: bundle.digest().into(),
            tenant_id: content.tenant_id,
            subscription_id: content.subscription_id,
            deployment_scope: content.deployment_scope.clone(),
            resource: finding.resource.clone(),
            template_digest: content.template_digest.clone(),
            parameter_digest: content.parameter_digest.clone(),
            justification,
            requested_at_ms: now,
            expires_at_ms: now + request.ttl_seconds * 1_000,
            correlation_id: caller.correlation_id,
        };
        tx.insert_exception(&exception).await?;
        let summary = json!({
            "exception_id": exception.id, "plan_id": plan.id, "rule": exception.rule,
            "resource": exception.resource, "policy_digest": exception.policy_digest,
            "evaluation_id": evaluation.id, "expires_at_ms": exception.expires_at_ms,
        });
        let evidence = plan_evidence(
            caller,
            &plan,
            EvidenceKind::ExceptionRequested,
            exception.id.to_string(),
            now,
            &summary,
        )?;
        tx.record(&evidence).await?;
        tx.commit().await?;
        Ok(exception)
    }

    pub async fn decide_exception(
        &self,
        name: &Slug,
        caller: Caller<'_>,
        id: Uuid,
        decision: Decision,
        comment: &str,
    ) -> Result<(ExceptionRecord, ExceptionStatus), PlanError> {
        let reason = reason(comment)?;
        let permission = Permission::ExceptionApprover;
        let mut tx = self.store.begin_plan(name).await?;
        self.authorize_head(&mut tx, caller, permission).await?;
        let record = tx.exception(id).await?.ok_or(PlanError::NotFound)?;
        owned(caller, permission, &record.request.owner)?;
        let plan = load(
            &mut tx,
            caller.principal,
            permission,
            &record.request.plan_id,
        )
        .await?;
        let actor = caller.principal.id;
        let governor = self.required(&mut tx).await?;
        // A revocation only removes authority, so staleness and authorship never prevent it.
        if decision != Decision::Revoke {
            let independent = actor != record.request.requested_by && actor != plan.requested_by;
            if !caller.principal.delegated || !independent {
                return Err(PlanError::Forbidden);
            }
            self.verify_plan(&mut tx, &plan).await?;
            if record.request.policy_digest != governor.bundle().digest() {
                return Err(PlanError::PolicyChanged);
            }
        }
        let now = tx.now().await?;
        record.lifecycle().permits(decision, now)?;
        let decided = Decided {
            actor,
            reason,
            decided_at_ms: now,
            correlation_id: caller.correlation_id,
        };
        let (kind, outcome) = match decision {
            Decision::Approve => (EvidenceKind::ExceptionReviewed, "approved"),
            Decision::Reject => (EvidenceKind::ExceptionReviewed, "rejected"),
            Decision::Revoke => (EvidenceKind::ExceptionRevoked, "revoked"),
        };
        match decision {
            Decision::Revoke => tx.insert_revocation(id, &decided).await?,
            _ => {
                tx.insert_review(id, decision == Decision::Approve, &decided)
                    .await?;
            }
        }
        let summary = json!({
            "exception_id": id, "decision": outcome, "rule": record.request.rule,
            "resource": record.request.resource, "expires_at_ms": record.request.expires_at_ms,
        });
        let evidence = plan_evidence(caller, &plan, kind, id.to_string(), now, &summary)?;
        tx.record(&evidence).await?;
        let updated = tx.exception(id).await?.ok_or(PlanError::NotFound)?;
        let status = updated.status(now);
        tx.commit().await?;
        Ok((updated, status))
    }

    pub async fn exception(
        &self,
        name: &Slug,
        caller: Caller<'_>,
        id: Uuid,
    ) -> Result<(ExceptionRecord, ExceptionStatus), PlanError> {
        let mut tx = self.store.begin_plan(name).await?;
        self.authorize_head(&mut tx, caller, Permission::GovernanceReader)
            .await?;
        let record = tx.exception(id).await?.ok_or(PlanError::NotFound)?;
        owned(caller, Permission::GovernanceReader, &record.request.owner)?;
        let status = record.status(tx.now().await?);
        tx.commit().await?;
        Ok((record, status))
    }

    async fn authorize_head(
        &self,
        tx: &mut S::Transaction,
        caller: Caller<'_>,
        permission: Permission,
    ) -> Result<(), PlanError> {
        owned_if(caller, permission, None)?;
        let head = tx.head().await?;
        owned_if(caller, permission, Some(head.event.owner()))
    }
}

fn owned(caller: Caller<'_>, permission: Permission, owner: &str) -> Result<(), PlanError> {
    let owner = Slug::parse(owner.to_owned()).map_err(PlanError::storage)?;
    owned_if(caller, permission, Some(&owner))
}

fn owned_if(
    caller: Caller<'_>,
    permission: Permission,
    owner: Option<&Slug>,
) -> Result<(), PlanError> {
    if caller.principal.allows(permission, owner) {
        Ok(())
    } else {
        Err(PlanError::Forbidden)
    }
}
