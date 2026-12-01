mod artifact;

use std::future::Future;

use platform_domain::Slug;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    EventRecord,
    access::{Permission, Principal, PrincipalId},
    evidence::EvidenceKind,
    execution::queries::PageSize,
    governance::{Clearance, GovernanceBinding, GovernanceTransaction, Governor, plan_evidence},
};
pub use artifact::{LandingZone, Plan, Planner, Targets, sha256};

#[derive(Debug, Error)]
pub enum PlanError {
    #[error("invalid Azure planning configuration")]
    Configuration,
    #[error("invalid planning request")]
    InvalidRequest,
    #[error("access denied")]
    Forbidden,
    #[error("workload, plan or approval not found")]
    NotFound,
    #[error("this revision has no completed local execution")]
    SourceNotReady,
    #[error("the workload has changed")]
    Stale,
    #[error("the plan, target or artifact binding has changed")]
    Mismatch,
    #[error("the approval does not authorize this operation")]
    WrongOperation,
    #[error("the approval has expired")]
    Expired,
    #[error("the approval has already been consumed")]
    Replayed,
    #[error("governance is not configured or not activated")]
    GovernanceDisabled,
    #[error("current governance evidence is required")]
    GovernanceRequired,
    #[error("a mandatory policy rule is violated or indeterminate")]
    GovernanceBlocked,
    #[error("the policy or its findings have changed")]
    PolicyChanged,
    #[error("the policy evaluation is too old")]
    EvaluationExpired,
    #[error("the rule cannot be exempted")]
    NotExemptable,
    #[error("an open exception already covers this finding")]
    ExceptionExists,
    #[error("the exception has already been decided")]
    ExceptionDecided,
    #[error("the exception is expired, revoked or otherwise inactive")]
    ExceptionInactive,
    #[error("stored evidence does not match its digest")]
    EvidenceIntegrity,
    #[error("planning storage failed")]
    Storage(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl PlanError {
    pub fn storage(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::Storage(Box::new(error))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    WhatIf,
    Apply,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub stream_version: i64,
    pub tenant_id: Uuid,
    pub subscription_id: Uuid,
    pub deployment_scope: String,
    pub template_digest: String,
    pub parameter_digest: String,
    pub plan_digest: String,
}

impl From<&Plan> for Binding {
    fn from(plan: &Plan) -> Self {
        Self {
            stream_version: plan.content.stream_version,
            tenant_id: plan.content.tenant_id,
            subscription_id: plan.content.subscription_id,
            deployment_scope: plan.content.deployment_scope.clone(),
            template_digest: plan.content.template_digest.clone(),
            parameter_digest: plan.content.parameter_digest.clone(),
            plan_digest: plan.plan_digest.clone(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub id: Uuid,
    pub plan_id: String,
    pub approved_by: PrincipalId,
    pub operation: Operation,
    pub binding: Binding,
    pub expires_at_ms: i64,
    pub consumed_at_ms: Option<i64>,
    pub consumed_by: Option<PrincipalId>,
    /// Absent on approvals issued without governance enforcement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub governance: Option<GovernanceBinding>,
}

impl Approval {
    /// Evidence content covers immutable fields only, so later collection reproduces its digest.
    pub fn issue_evidence(&self) -> Value {
        json!({
            "approval_id": self.id, "plan_id": self.plan_id, "operation": self.operation,
            "binding": self.binding, "approved_by": self.approved_by,
            "expires_at_ms": self.expires_at_ms, "governance": self.governance,
        })
    }

    pub fn consumption_evidence(&self, consumer: PrincipalId, consumed_at_ms: i64) -> Value {
        json!({
            "approval_id": self.id, "plan_id": self.plan_id, "operation": self.operation,
            "consumed_by": consumer, "consumed_at_ms": consumed_at_ms,
            "cloud_execution_enabled": false,
        })
    }
}

#[derive(Serialize)]
pub struct ApprovalStatus {
    #[serde(flatten)]
    pub approval: Approval,
    pub expired: bool,
}

#[derive(Serialize)]
pub struct Validation {
    pub approval_id: Uuid,
    pub operation: Operation,
    pub status: &'static str,
    pub cloud_execution_enabled: bool,
}

pub struct Source {
    pub event: EventRecord,
    pub receipt_job_id: Uuid,
}

pub trait PlanningStore: Send + Sync {
    type Transaction: PlanningTransaction;
    fn begin_plan(
        &self,
        name: &Slug,
    ) -> impl Future<Output = Result<Self::Transaction, PlanError>> + Send;
}

pub trait PlanningTransaction: GovernanceTransaction {
    fn head(&mut self) -> impl Future<Output = Result<EventRecord, PlanError>> + Send;
    fn source(
        &mut self,
        event: EventRecord,
    ) -> impl Future<Output = Result<Source, PlanError>> + Send;
    fn now(&mut self) -> impl Future<Output = Result<i64, PlanError>> + Send;
    fn plan(&mut self, id: &str) -> impl Future<Output = Result<Option<Plan>, PlanError>> + Send;
    fn insert_plan(&mut self, plan: &Plan) -> impl Future<Output = Result<(), PlanError>> + Send;
    fn approval(
        &mut self,
        id: Uuid,
        plan_id: &str,
    ) -> impl Future<Output = Result<Approval, PlanError>> + Send;
    fn insert_approval(
        &mut self,
        approval: &Approval,
    ) -> impl Future<Output = Result<(), PlanError>> + Send;
    fn consume(
        &mut self,
        id: Uuid,
        actor: PrincipalId,
        valid_until_ms: i64,
    ) -> impl Future<Output = Result<i64, PlanError>> + Send;
    fn commit(self) -> impl Future<Output = Result<(), PlanError>> + Send;
}

/// Plans of one workload in creation order. `teams` restricts every row to its recorded owner.
pub trait PlanReader: Send + Sync {
    fn plans(
        &self,
        workload: &Slug,
        teams: &[String],
        after: i64,
        size: PageSize,
    ) -> impl Future<Output = Result<Vec<Plan>, PlanError>> + Send;
}

/// The authenticated principal and the request correlation ID recorded with its evidence.
#[derive(Clone, Copy)]
pub struct Caller<'a> {
    pub principal: &'a Principal,
    pub correlation_id: Uuid,
}

pub struct Planning<S> {
    pub(crate) store: S,
    pub(crate) planner: Planner,
    pub(crate) governor: Option<Governor>,
}

impl<S: PlanningStore> Planning<S> {
    pub fn new(store: S, planner: Planner, governor: Option<Governor>) -> Self {
        Self {
            store,
            planner,
            governor,
        }
    }

    pub fn planner(&self) -> &Planner {
        &self.planner
    }

    /// Whether this instance evaluates policy before it lets an approval pass.
    pub fn governed(&self) -> bool {
        self.governor.is_some()
    }

    pub async fn create(
        &self,
        name: &Slug,
        caller: Caller<'_>,
        version: i64,
    ) -> Result<Plan, PlanError> {
        let actor = caller.principal;
        authorize(actor, Permission::Planner, None)?;
        if version < 1 {
            return Err(PlanError::InvalidRequest);
        }
        let mut tx = self.store.begin_plan(name).await?;
        let head = tx.head().await?;
        authorize(actor, Permission::Planner, Some(head.event.owner()))?;
        if head.stream_version != version {
            return Err(PlanError::Stale);
        }
        let source = tx.source(head).await?;
        let (content, bytes) = self.planner.artifacts(&source)?;
        let id = content.id()?;
        let plan = match tx.plan(&id).await? {
            Some(plan) => {
                plan.verify()?;
                if plan.content != content {
                    return Err(PlanError::Mismatch);
                }
                plan
            }
            None => {
                let plan = Plan::seal(content, bytes, tx.now().await?, actor.id)?;
                tx.insert_plan(&plan).await?;
                let evidence = plan_evidence(
                    caller,
                    &plan,
                    EvidenceKind::InfrastructurePlan,
                    plan.id.clone(),
                    plan.created_at_ms,
                    &plan.evidence_content(),
                )?;
                tx.record(&evidence).await?;
                plan
            }
        };
        tx.commit().await?;
        Ok(plan)
    }

    pub async fn get(&self, name: &Slug, actor: &Principal, id: &str) -> Result<Plan, PlanError> {
        let mut tx = self.store.begin_plan(name).await?;
        let plan = load(&mut tx, actor, Permission::Reader, id).await?;
        tx.commit().await?;
        Ok(plan)
    }

    pub async fn approval(
        &self,
        name: &Slug,
        actor: &Principal,
        id: &str,
        approval_id: Uuid,
    ) -> Result<ApprovalStatus, PlanError> {
        let mut tx = self.store.begin_plan(name).await?;
        let plan = load(&mut tx, actor, Permission::Reader, id).await?;
        let approval = tx.approval(approval_id, &plan.id).await?;
        let expired = tx.now().await? >= approval.expires_at_ms;
        tx.commit().await?;
        Ok(ApprovalStatus { approval, expired })
    }

    pub async fn approve(
        &self,
        name: &Slug,
        caller: Caller<'_>,
        id: &str,
        request: ApprovalRequest,
    ) -> Result<Approval, PlanError> {
        let actor = caller.principal;
        if !(1..=3600).contains(&request.ttl_seconds) {
            return Err(PlanError::InvalidRequest);
        }
        let mut tx = self.store.begin_plan(name).await?;
        let plan = load(&mut tx, actor, Permission::Approver, id).await?;
        if !actor.delegated || actor.id == plan.requested_by {
            return Err(PlanError::Forbidden);
        }
        self.verify_current(&mut tx, &plan, &request.check.binding)
            .await?;
        let clearance = self
            .clearance(&mut tx, &plan, request.evaluation_id)
            .await?;
        let issued_at_ms = tx.now().await?;
        let approval = Approval {
            id: Uuid::new_v4(),
            plan_id: plan.id.clone(),
            approved_by: actor.id,
            operation: request.check.operation,
            binding: request.check.binding,
            expires_at_ms: issued_at_ms + request.ttl_seconds * 1_000,
            consumed_at_ms: None,
            consumed_by: None,
            governance: clearance.map(|clearance| clearance.binding),
        };
        tx.insert_approval(&approval).await?;
        let evidence = plan_evidence(
            caller,
            &plan,
            EvidenceKind::ApprovalIssued,
            approval.id.to_string(),
            issued_at_ms,
            &approval.issue_evidence(),
        )?;
        tx.record(&evidence).await?;
        tx.commit().await?;
        Ok(approval)
    }

    pub async fn validate(
        &self,
        name: &Slug,
        caller: Caller<'_>,
        id: &str,
        approval_id: Uuid,
        check: Check,
    ) -> Result<Validation, PlanError> {
        let actor = caller.principal;
        let mut tx = self.store.begin_plan(name).await?;
        let plan = load(&mut tx, actor, Permission::Operator, id).await?;
        let approval = tx.approval(approval_id, &plan.id).await?;
        if actor.id == approval.approved_by {
            return Err(PlanError::Forbidden);
        }
        if check.operation != approval.operation {
            return Err(PlanError::WrongOperation);
        }
        if approval.binding != check.binding {
            return Err(PlanError::Mismatch);
        }
        self.verify_current(&mut tx, &plan, &check.binding).await?;
        if approval.consumed_at_ms.is_some() {
            return Err(PlanError::Replayed);
        }
        // An approval keeps the authority it was issued with. One issued before enforcement has no
        // governance binding and cannot be consumed once a policy is active.
        let evaluation = approval.governance.as_ref().map(|g| g.evaluation_id);
        let valid_until_ms = match self.clearance(&mut tx, &plan, evaluation).await? {
            None => i64::MAX,
            Some(Clearance {
                binding,
                valid_until_ms,
            }) => {
                if approval.governance.as_ref() != Some(&binding) {
                    return Err(PlanError::PolicyChanged);
                }
                valid_until_ms
            }
        };
        let consumed_at_ms = tx.consume(approval.id, actor.id, valid_until_ms).await?;
        let evidence = plan_evidence(
            caller,
            &plan,
            EvidenceKind::ApprovalConsumed,
            approval.id.to_string(),
            consumed_at_ms,
            &approval.consumption_evidence(actor.id, consumed_at_ms),
        )?;
        tx.record(&evidence).await?;
        tx.commit().await?;
        Ok(Validation {
            approval_id,
            operation: check.operation,
            status: "validated_offline",
            cloud_execution_enabled: false,
        })
    }

    async fn verify_current(
        &self,
        tx: &mut S::Transaction,
        plan: &Plan,
        binding: &Binding,
    ) -> Result<(), PlanError> {
        self.verify_plan(tx, plan).await?;
        if *binding != Binding::from(plan) {
            return Err(PlanError::Mismatch);
        }
        Ok(())
    }

    pub(crate) async fn verify_plan(
        &self,
        tx: &mut S::Transaction,
        plan: &Plan,
    ) -> Result<(), PlanError> {
        let head = tx.head().await?;
        if head.stream_version != plan.content.stream_version
            || head.event_id != plan.content.event_id
        {
            return Err(PlanError::Stale);
        }
        let (current, _) = self.planner.artifacts(&tx.source(head).await?)?;
        if current != plan.content {
            return Err(PlanError::Mismatch);
        }
        Ok(())
    }
}

pub(crate) async fn load(
    tx: &mut impl PlanningTransaction,
    actor: &Principal,
    permission: Permission,
    id: &str,
) -> Result<Plan, PlanError> {
    authorize(actor, permission, None)?;
    let head = tx.head().await?;
    authorize(actor, permission, Some(head.event.owner()))?;
    let plan = tx.plan(id).await?.ok_or(PlanError::NotFound)?;
    let owner = Slug::parse(plan.content.owner.clone()).map_err(PlanError::storage)?;
    authorize(actor, permission, Some(&owner))?;
    plan.verify()?;
    Ok(plan)
}

fn authorize(
    actor: &Principal,
    permission: Permission,
    owner: Option<&Slug>,
) -> Result<(), PlanError> {
    if actor.allows(permission, owner) {
        Ok(())
    } else {
        Err(PlanError::Forbidden)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalRequest {
    pub check: Check,
    pub ttl_seconds: i64,
    /// Required while governance is enforced.
    pub evaluation_id: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub operation: Operation,
    pub binding: Binding,
}
