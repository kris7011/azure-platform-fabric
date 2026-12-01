use std::{future::Future, sync::Arc, time::Instant};

use axum::{
    Extension, Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use platform_application::{
    access::{Actor, Permission, Principal},
    execution::queries::PageSize,
    planning::{ApprovalRequest, Caller, Check, PlanError, PlanReader, Planner, Planning, Targets},
};
use platform_domain::Slug;
use platform_infrastructure::telemetry::{TRACE_TARGET, metrics::GovernanceOperation};
use serde::Deserialize;
use serde_json::json;
use tracing::Instrument;
use uuid::Uuid;

use crate::{
    AppState, auth,
    correlation::{CorrelationId, hyphenated_uuid},
    error::{ApiError, ErrorKind},
};

pub(super) const NO_STORE: [(header::HeaderName, &str); 1] = [(header::CACHE_CONTROL, "no-store")];
type PlanPath = Result<Path<(String, String)>, PathRejection>;
type ApprovalPath = Result<Path<(String, String, String)>, PathRejection>;

pub fn planner_from_env() -> Result<Option<Planner>, &'static str> {
    if std::env::var_os("AZURE_PLAN_TARGETS").is_none()
        && std::env::var_os("AZURE_PLAN_TEMPLATE").is_none()
    {
        return Ok(None);
    }
    let targets = targets_from_env()?;
    let template = auth::configured_file("AZURE_PLAN_TEMPLATE", 2 * 1024 * 1024)?;
    Planner::new(targets, &template)
        .map(Some)
        .map_err(|_| "Invalid Azure target configuration or compiled workload template")
}

pub(super) fn targets_from_env() -> Result<Targets, &'static str> {
    let targets = auth::configured_file("AZURE_PLAN_TARGETS", 64 * 1024)?;
    serde_json::from_slice(&targets).map_err(|_| "Invalid Azure planning target configuration")
}

pub(super) fn caller(principal: &Principal, id: CorrelationId) -> Caller<'_> {
    Caller {
        principal,
        correlation_id: id.value(),
    }
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/workloads/{name}/azure-plans", get(list).post(create))
        .route("/v1/landing-zones", get(landing_zones))
        .route("/v1/workloads/{name}/azure-plans/{plan_id}", get(get_plan))
        .route(
            "/v1/workloads/{name}/azure-plans/{plan_id}/approvals",
            post(approve),
        )
        .route(
            "/v1/workloads/{name}/azure-plans/{plan_id}/approvals/{approval_id}",
            get(get_approval),
        )
        .route(
            "/v1/workloads/{name}/azure-plans/{plan_id}/approvals/{approval_id}/validate",
            post(validate),
        )
}

impl From<PlanError> for ErrorKind {
    fn from(value: PlanError) -> Self {
        match value {
            PlanError::Configuration | PlanError::Storage(_) => Self::Internal,
            PlanError::InvalidRequest => Self::InvalidAzureRequest,
            PlanError::Forbidden => Self::Forbidden,
            PlanError::NotFound => Self::AzureEvidenceNotFound,
            PlanError::SourceNotReady => Self::AzureSourceNotReady,
            PlanError::Stale => Self::StaleVersion,
            PlanError::Mismatch => Self::AzureBindingMismatch,
            PlanError::WrongOperation => Self::AzureWrongOperation,
            PlanError::Expired => Self::AzureApprovalExpired,
            PlanError::Replayed => Self::AzureApprovalReplayed,
            PlanError::GovernanceDisabled => Self::GovernanceDisabled,
            PlanError::GovernanceRequired => Self::GovernanceRequired,
            PlanError::GovernanceBlocked => Self::GovernanceBlocked,
            PlanError::PolicyChanged => Self::PolicyChanged,
            PlanError::EvaluationExpired => Self::PolicyEvaluationExpired,
            PlanError::NotExemptable => Self::PolicyRuleNotExemptable,
            PlanError::ExceptionExists => Self::PolicyExceptionExists,
            PlanError::ExceptionDecided => Self::PolicyExceptionDecided,
            PlanError::ExceptionInactive => Self::PolicyExceptionInactive,
            PlanError::EvidenceIntegrity => Self::EvidenceIntegrity,
        }
    }
}

pub(super) fn access<'a>(
    state: &'a AppState,
    actor: &'a Actor,
    permission: Permission,
    id: CorrelationId,
) -> Result<
    (
        &'a Planning<platform_infrastructure::postgres::Postgres>,
        &'a Principal,
    ),
    ApiError,
> {
    let Actor::Authenticated(principal) = actor else {
        return Err(id.error(ErrorKind::Forbidden));
    };
    auth::require(actor, permission, None, id)?;
    let service = state
        .planning
        .as_ref()
        .ok_or_else(|| id.error(ErrorKind::AzurePlanningDisabled))?;
    Ok((service, principal))
}

/// Measures one operation. A rejection is an outcome of its own and never a server failure.
pub(super) async fn observed<T>(
    state: &AppState,
    operation: GovernanceOperation,
    call: impl Future<Output = Result<T, PlanError>>,
) -> Result<T, PlanError> {
    let start = Instant::now();
    let name = operation.as_str();
    let span = tracing::info_span!(target: TRACE_TARGET, "governance.operation", operation = name);
    let result = call.instrument(span).await;
    state
        .database
        .metrics()
        .governance(operation, start, &result);
    result
}

pub(super) fn plan_id(value: &str, id: CorrelationId) -> Result<(), ApiError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(id.error(ErrorKind::InvalidAzureRequest));
    }
    Ok(())
}

pub(super) fn approval_id(value: &str, id: CorrelationId) -> Result<Uuid, ApiError> {
    hyphenated_uuid(value)
        .filter(|id| !id.is_nil())
        .ok_or_else(|| id.error(ErrorKind::InvalidAzureRequest))
}

pub(super) fn body<T>(
    body: Result<Json<T>, JsonRejection>,
    id: CorrelationId,
) -> Result<T, ApiError> {
    body.map(|Json(body)| body).map_err(|error| {
        let kind = error.into();
        id.error(if matches!(kind, ErrorKind::InvalidJson) {
            ErrorKind::InvalidAzureRequest
        } else {
            kind
        })
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    stream_version: i64,
}

async fn create(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<Create>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let (service, principal) = access(&state, &actor, Permission::Planner, id)?;
    let Path(name) = path.map_err(|_| id.error(ErrorKind::InvalidAzureRequest))?;
    let name = auth::workload_name(name, id)?;
    let version = self::body(body, id)?.stream_version;
    let plan = observed(
        &state,
        GovernanceOperation::PlanCreate,
        service.create(&name, caller(principal, id), version),
    )
    .await
    .map_err(|error| id.error(error.into()))?;
    Ok((NO_STORE, Json(plan)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageQuery {
    after: Option<i64>,
    limit: Option<u16>,
}

/// Lists the plans whose recorded owner is one of the caller's teams.
async fn list(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let (_, principal) = access(&state, &actor, Permission::Reader, id)?;
    let Path(name) = path.map_err(|_| id.error(ErrorKind::InvalidAzureRequest))?;
    let name = auth::workload_name(name, id)?;
    auth::require_reader(&state, &actor, &name, id).await?;
    let invalid = || id.error(ErrorKind::InvalidAzureRequest);
    let Query(query) = query.map_err(|_| invalid())?;
    let size = PageSize::new(query.limit.unwrap_or(20)).ok_or_else(invalid)?;
    let after = query.after.unwrap_or(0);
    if after < 0 {
        return Err(invalid());
    }
    let teams: Vec<_> = principal.teams.iter().map(Slug::to_string).collect();
    let mut plans = state
        .database
        .plans(&name, &teams, after, size)
        .await
        .map_err(|error| id.error(error.into()))?;
    let more = plans.len() > size.limit();
    plans.truncate(size.limit());
    let next = more.then(|| after + plans.len() as i64);
    Ok((NO_STORE, Json(json!({"items": plans, "next_after": next}))))
}

/// Configuration only. No value here was read from Azure.
async fn landing_zones(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
) -> Result<impl IntoResponse, ApiError> {
    let (service, _) = access(&state, &actor, Permission::Planner, id)?;
    let planner = service.planner();
    Ok((
        NO_STORE,
        Json(json!({
            "status": "configured", "deployed": false, "tenant_id": planner.tenant_id(),
            "template_digest": planner.template_digest(), "zones": planner.landing_zones(),
        })),
    ))
}

async fn get_plan(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: PlanPath,
) -> Result<impl IntoResponse, ApiError> {
    let (service, principal) = access(&state, &actor, Permission::Reader, id)?;
    let Path((name, plan)) = path.map_err(|_| id.error(ErrorKind::InvalidAzureRequest))?;
    let name = auth::workload_name(name, id)?;
    plan_id(&plan, id)?;
    let plan = service
        .get(&name, principal, &plan)
        .await
        .map_err(|error| id.error(error.into()))?;
    Ok((NO_STORE, Json(plan)))
}

async fn approve(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: PlanPath,
    body: Result<Json<ApprovalRequest>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let (service, principal) = access(&state, &actor, Permission::Approver, id)?;
    let Path((name, plan)) = path.map_err(|_| id.error(ErrorKind::InvalidAzureRequest))?;
    let name = auth::workload_name(name, id)?;
    plan_id(&plan, id)?;
    let request = self::body(body, id)?;
    let approval = observed(
        &state,
        GovernanceOperation::ApprovalIssue,
        service.approve(&name, caller(principal, id), &plan, request),
    )
    .await
    .map_err(|error| id.error(error.into()))?;
    Ok((StatusCode::CREATED, NO_STORE, Json(approval)))
}

async fn get_approval(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: ApprovalPath,
) -> Result<impl IntoResponse, ApiError> {
    let (service, principal) = access(&state, &actor, Permission::Reader, id)?;
    let Path((name, plan, approval)) =
        path.map_err(|_| id.error(ErrorKind::InvalidAzureRequest))?;
    let name = auth::workload_name(name, id)?;
    plan_id(&plan, id)?;
    let status = service
        .approval(&name, principal, &plan, approval_id(&approval, id)?)
        .await
        .map_err(|error| id.error(error.into()))?;
    Ok((NO_STORE, Json(status)))
}

async fn validate(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: ApprovalPath,
    body: Result<Json<Check>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let (service, principal) = access(&state, &actor, Permission::Operator, id)?;
    let Path((name, plan, approval)) =
        path.map_err(|_| id.error(ErrorKind::InvalidAzureRequest))?;
    let name = auth::workload_name(name, id)?;
    plan_id(&plan, id)?;
    let (approval, check) = (approval_id(&approval, id)?, self::body(body, id)?);
    let result = observed(
        &state,
        GovernanceOperation::ApprovalValidate,
        service.validate(&name, caller(principal, id), &plan, approval, check),
    )
    .await
    .map_err(|error| id.error(error.into()))?;
    Ok((NO_STORE, Json(result)))
}
