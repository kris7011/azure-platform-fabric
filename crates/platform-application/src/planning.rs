mod artifact;

use std::future::Future;

use platform_domain::Slug;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    EventRecord,
    access::{Permission, Principal, PrincipalId},
};
pub use artifact::{Plan, Planner, Targets, sha256};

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

pub trait PlanningTransaction: Send {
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
    ) -> impl Future<Output = Result<(), PlanError>> + Send;
    fn commit(self) -> impl Future<Output = Result<(), PlanError>> + Send;
}

pub struct Planning<S> {
    store: S,
    planner: Planner,
}

impl<S: PlanningStore> Planning<S> {
    pub fn new(store: S, planner: Planner) -> Self {
        Self { store, planner }
    }

    pub async fn create(
        &self,
        name: &Slug,
        actor: &Principal,
        version: i64,
    ) -> Result<Plan, PlanError> {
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
        actor: &Principal,
        id: &str,
        request: ApprovalRequest,
    ) -> Result<Approval, PlanError> {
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
        let approval = Approval {
            id: Uuid::new_v4(),
            plan_id: plan.id,
            approved_by: actor.id,
            operation: request.check.operation,
            binding: request.check.binding,
            expires_at_ms: tx.now().await? + request.ttl_seconds * 1_000,
            consumed_at_ms: None,
            consumed_by: None,
        };
        tx.insert_approval(&approval).await?;
        tx.commit().await?;
        Ok(approval)
    }

    pub async fn validate(
        &self,
        name: &Slug,
        actor: &Principal,
        id: &str,
        approval_id: Uuid,
        check: Check,
    ) -> Result<Validation, PlanError> {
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
        tx.consume(approval.id, actor.id).await?;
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
        let head = tx.head().await?;
        if head.stream_version != plan.content.stream_version
            || head.event_id != plan.content.event_id
        {
            return Err(PlanError::Stale);
        }
        let (current, _) = self.planner.artifacts(&tx.source(head).await?)?;
        if current != plan.content || *binding != Binding::from(plan) {
            return Err(PlanError::Mismatch);
        }
        Ok(())
    }
}

async fn load(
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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub operation: Operation,
    pub binding: Binding,
}
