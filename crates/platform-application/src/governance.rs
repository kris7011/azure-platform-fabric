mod arm;
mod bundle;
mod exceptions;
mod rules;
mod service;

use std::future::Future;

use platform_domain::{finops::CostAllocationId, governance::ExceptionStatus};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    access::PrincipalId,
    evidence::{Evidence, SourceClass},
    execution::queries::PageSize,
    planning::{Plan, PlanError, Planner, PlanningTransaction, sha256},
};
pub use bundle::{Bundle, EVALUATOR_VERSION, EffectName, MAX_BUNDLE_BYTES};
pub use exceptions::{Decided, ExceptionRecord, ExceptionRequest, PolicyException, StatusName};
pub use rules::{Finding, OutcomeName};
pub(crate) use service::plan_evidence;

pub const EVALUATION_SCHEMA: &str = "platform.fabric/policy-evaluation/v1";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum GateDecision {
    Allowed,
    Blocked,
}

/// An immutable snapshot. `provenance` is always an offline evaluation of local artifacts.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Evaluation {
    pub schema: String,
    pub id: Uuid,
    pub workload: String,
    pub owner: String,
    pub stream_version: i64,
    pub event_id: Uuid,
    pub plan_id: String,
    pub plan_digest: String,
    pub tenant_id: Uuid,
    pub subscription_id: Uuid,
    pub deployment_scope: String,
    pub template_digest: String,
    pub parameter_digest: String,
    pub policy_name: String,
    pub policy_version: i32,
    pub policy_digest: String,
    pub evaluator_version: u32,
    pub evaluated_at_ms: i64,
    pub evaluated_by: PrincipalId,
    pub correlation_id: Uuid,
    pub provenance: SourceClass,
    pub decision: GateDecision,
    pub findings: Vec<Finding>,
    /// Digest of the findings before exceptions. Equal inputs and policy reproduce it.
    pub artifact_findings_digest: String,
    pub evaluation_digest: String,
}

impl Evaluation {
    fn digest(&self) -> Result<String, PlanError> {
        let unsigned = Self {
            evaluation_digest: String::new(),
            ..self.clone()
        };
        digest(&unsigned)
    }

    fn seal(mut self) -> Result<Self, PlanError> {
        self.evaluation_digest = self.digest()?;
        Ok(self)
    }

    pub fn verify(&self) -> Result<(), PlanError> {
        if self.schema == EVALUATION_SCHEMA && self.evaluation_digest == self.digest()? {
            Ok(())
        } else {
            Err(PlanError::EvidenceIntegrity)
        }
    }
}

fn digest(value: &impl Serialize) -> Result<String, PlanError> {
    let bytes = serde_json::to_vec(value).map_err(PlanError::storage)?;
    Ok(sha256(&bytes))
}

/// The governance evidence bound to one approval.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GovernanceBinding {
    pub evaluation_id: Uuid,
    pub evaluation_digest: String,
    pub policy_digest: String,
}

/// A binding and the last instant at which its evidence is valid.
pub struct Clearance {
    pub binding: GovernanceBinding,
    pub valid_until_ms: i64,
}

struct Judgement {
    findings: Vec<Finding>,
    artifact_digest: String,
    decision: GateDecision,
    valid_until_ms: i64,
}

pub struct Governor {
    bundle: Bundle,
}

impl Governor {
    pub fn new(bundle: Bundle) -> Self {
        Self { bundle }
    }

    pub fn bundle(&self) -> &Bundle {
        &self.bundle
    }

    fn judge(
        &self,
        planner: &Planner,
        plan: &Plan,
        exceptions: &[ExceptionRecord],
        now_ms: i64,
    ) -> Result<Judgement, PlanError> {
        let content = &plan.content;
        let parameters =
            serde_json::from_str(&plan.parameters_json).map_err(|_| PlanError::Mismatch)?;
        let graph = arm::read(planner.template(), &parameters);
        let slug = |value: &str| {
            platform_domain::Slug::parse(value.to_owned()).map_err(|_| PlanError::Mismatch)
        };
        let expected = rules::Expected {
            owner: &content.owner,
            environment: &content.environment,
            cost_allocation: &CostAllocationId::new(
                &slug(&content.owner)?,
                &slug(&content.workload)?,
            ),
            scope: &content.deployment_scope,
        };
        let mut findings = rules::evaluate(&self.bundle, &graph, &expected);
        let artifact_digest = digest(&(&self.bundle.digest(), &findings))?;
        let mut valid_until_ms = i64::MAX;
        for finding in &mut findings {
            if finding.outcome != OutcomeName::NonCompliant {
                continue;
            }
            let exception = exceptions.iter().find(|exception| {
                exception.status(now_ms) == ExceptionStatus::Active
                    && exception.request.covers(plan, finding, &self.bundle)
            });
            if let Some(exception) = exception {
                finding.outcome = OutcomeName::Exempt;
                finding.exception_id = Some(exception.request.id);
                valid_until_ms = valid_until_ms.min(exception.request.expires_at_ms);
            }
        }
        let decision = if findings.iter().any(Finding::blocks) {
            GateDecision::Blocked
        } else {
            GateDecision::Allowed
        };
        Ok(Judgement {
            findings,
            artifact_digest,
            decision,
            valid_until_ms,
        })
    }

    /// Verifies that a stored evaluation still describes this plan, this policy and the exceptions
    /// that are active now. Callers hold the workload stream lock and the shared policy lock.
    pub(crate) async fn clear(
        &self,
        tx: &mut impl PlanningTransaction,
        planner: &Planner,
        plan: &Plan,
        evaluation_id: Uuid,
    ) -> Result<Clearance, PlanError> {
        let evaluation = tx
            .evaluation(evaluation_id)
            .await?
            .ok_or(PlanError::GovernanceRequired)?;
        evaluation.verify()?;
        if evaluation.plan_id != plan.id
            || evaluation.plan_digest != plan.plan_digest
            || evaluation.workload != plan.content.workload
        {
            return Err(PlanError::Mismatch);
        }
        if evaluation.policy_digest != self.bundle.digest() {
            return Err(PlanError::PolicyChanged);
        }
        let now = tx.now().await?;
        let age_limit = evaluation
            .evaluated_at_ms
            .saturating_add(self.bundle.max_evaluation_age_ms());
        if now >= age_limit {
            return Err(PlanError::EvaluationExpired);
        }
        let exceptions = tx.exceptions(&plan.id).await?;
        let current = self.judge(planner, plan, &exceptions, now)?;
        if current.artifact_digest != evaluation.artifact_findings_digest {
            return Err(PlanError::PolicyChanged);
        }
        // Every exception the reviewed snapshot relied on must still be active.
        let relied_on = evaluation.findings.iter().filter_map(|f| f.exception_id);
        for id in relied_on {
            if !current.findings.iter().any(|f| f.exception_id == Some(id)) {
                return Err(PlanError::ExceptionInactive);
            }
        }
        if evaluation.decision != GateDecision::Allowed || current.decision != GateDecision::Allowed
        {
            return Err(PlanError::GovernanceBlocked);
        }
        Ok(Clearance {
            binding: GovernanceBinding {
                evaluation_id,
                evaluation_digest: evaluation.evaluation_digest,
                policy_digest: evaluation.policy_digest,
            },
            valid_until_ms: age_limit.min(current.valid_until_ms),
        })
    }
}

/// Writes join the planning transaction, so evidence, decisions and the stream lock commit together.
pub trait GovernanceTransaction: Send {
    /// Takes the shared policy lock and returns the digest of the activated bundle, if any.
    fn enforced_policy(&mut self)
    -> impl Future<Output = Result<Option<String>, PlanError>> + Send;
    fn evaluation(
        &mut self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<Evaluation>, PlanError>> + Send;
    fn insert_evaluation(
        &mut self,
        evaluation: &Evaluation,
    ) -> impl Future<Output = Result<(), PlanError>> + Send;
    fn exceptions(
        &mut self,
        plan_id: &str,
    ) -> impl Future<Output = Result<Vec<ExceptionRecord>, PlanError>> + Send;
    fn exception(
        &mut self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<ExceptionRecord>, PlanError>> + Send;
    fn insert_exception(
        &mut self,
        exception: &PolicyException,
    ) -> impl Future<Output = Result<(), PlanError>> + Send;
    fn insert_review(
        &mut self,
        id: Uuid,
        approved: bool,
        decided: &Decided,
    ) -> impl Future<Output = Result<(), PlanError>> + Send;
    fn insert_revocation(
        &mut self,
        id: Uuid,
        decided: &Decided,
    ) -> impl Future<Output = Result<(), PlanError>> + Send;
    fn record(&mut self, evidence: &Evidence)
    -> impl Future<Output = Result<(), PlanError>> + Send;
    /// Adds missing evidence for durable records that existed before this transaction.
    fn collect_evidence(&mut self) -> impl Future<Output = Result<(), PlanError>> + Send;
}

pub struct Page {
    pub after: i64,
    pub size: PageSize,
}

#[derive(Serialize)]
pub struct EvaluationEntry {
    pub sequence: i64,
    pub evaluation: Evaluation,
}

pub struct ExceptionEntry {
    pub sequence: i64,
    pub record: ExceptionRecord,
    pub status: ExceptionStatus,
}

/// Bounded reads. `teams` restricts every row to its recorded owner.
pub trait GovernanceReader: Send + Sync {
    fn evaluations(
        &self,
        workload: &str,
        teams: &[String],
        page: Page,
    ) -> impl Future<Output = Result<Vec<EvaluationEntry>, PlanError>> + Send;
    fn exception_page(
        &self,
        workload: &str,
        teams: &[String],
        page: Page,
    ) -> impl Future<Output = Result<Vec<ExceptionEntry>, PlanError>> + Send;
}
