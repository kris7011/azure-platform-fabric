use platform_domain::governance::{ExceptionLifecycle, ExceptionStatus, Review, Rule};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Bundle, Finding};
use crate::{
    access::PrincipalId,
    planning::{Plan, PlanError},
};

/// One exact rule on one exact resource of one sealed plan. There is no wildcard form.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PolicyException {
    pub id: Uuid,
    pub requested_by: PrincipalId,
    pub workload: String,
    pub owner: String,
    pub stream_version: i64,
    pub plan_id: String,
    pub plan_digest: String,
    pub evaluation_id: Uuid,
    pub rule: String,
    pub rule_version: String,
    pub policy_name: String,
    pub policy_version: i32,
    pub policy_digest: String,
    pub tenant_id: Uuid,
    pub subscription_id: Uuid,
    pub deployment_scope: String,
    pub resource: String,
    pub template_digest: String,
    pub parameter_digest: String,
    pub justification: String,
    pub requested_at_ms: i64,
    pub expires_at_ms: i64,
    pub correlation_id: Uuid,
}

impl PolicyException {
    pub(super) fn covers(&self, plan: &Plan, finding: &Finding, bundle: &Bundle) -> bool {
        let content = &plan.content;
        let exemptable = self.rule.parse().is_ok_and(Rule::exemptable);
        exemptable
            && self.rule == finding.rule
            && self.rule_version == finding.rule_version
            && self.resource == finding.resource
            && self.policy_digest == bundle.digest()
            && self.plan_id == plan.id
            && self.plan_digest == plan.plan_digest
            && self.workload == content.workload
            && self.owner == content.owner
            && self.stream_version == content.stream_version
            && self.tenant_id == content.tenant_id
            && self.subscription_id == content.subscription_id
            && self.deployment_scope == content.deployment_scope
            && self.template_digest == content.template_digest
            && self.parameter_digest == content.parameter_digest
    }
}

#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
pub struct Decided {
    pub actor: PrincipalId,
    pub reason: String,
    pub decided_at_ms: i64,
    pub correlation_id: Uuid,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExceptionRecord {
    pub request: PolicyException,
    pub review: Option<(Review, Decided)>,
    pub revocation: Option<Decided>,
}

impl ExceptionRecord {
    pub fn lifecycle(&self) -> ExceptionLifecycle {
        ExceptionLifecycle {
            expires_at_ms: self.request.expires_at_ms,
            review: self.review.as_ref().map(|(review, _)| *review),
            revoked: self.revocation.is_some(),
        }
    }

    pub fn status(&self, now_ms: i64) -> ExceptionStatus {
        self.lifecycle().status(now_ms)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum StatusName {
    Requested,
    Active,
    Rejected,
    Revoked,
    Expired,
}

impl From<ExceptionStatus> for StatusName {
    fn from(value: ExceptionStatus) -> Self {
        match value {
            ExceptionStatus::Requested => Self::Requested,
            ExceptionStatus::Active => Self::Active,
            ExceptionStatus::Rejected => Self::Rejected,
            ExceptionStatus::Revoked => Self::Revoked,
            ExceptionStatus::Expired => Self::Expired,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExceptionRequest {
    pub plan_id: String,
    pub evaluation_id: Uuid,
    pub rule: String,
    pub resource: String,
    pub justification: String,
    pub ttl_seconds: i64,
}

pub(super) fn reason(value: &str) -> Result<String, PlanError> {
    let value = value.trim();
    let length = value.chars().count();
    if !(10..=500).contains(&length) || value.chars().any(char::is_control) {
        return Err(PlanError::InvalidRequest);
    }
    Ok(value.to_owned())
}
