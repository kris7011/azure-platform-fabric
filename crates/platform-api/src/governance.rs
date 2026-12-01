use std::sync::Arc;

use axum::{
    Extension, Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use platform_application::{
    access::{Actor, Permission, Principal},
    compliance::ControlReport,
    evidence::{EvidenceReader, EvidenceScope},
    execution::queries::PageSize,
    finops::{BudgetQuery, CostQuery, FinOpsReader},
    governance::{
        Bundle, ExceptionRecord, ExceptionRequest, GateDecision, GovernanceReader, Governor,
        MAX_BUNDLE_BYTES, Page, StatusName,
    },
    planning::{PlanError, Planning},
};
use platform_domain::{
    Slug,
    finops::BillingPeriod,
    governance::{Decision, ExceptionStatus, Review},
};
use platform_infrastructure::{postgres::Postgres, telemetry::metrics::GovernanceOperation};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    AppState, auth,
    correlation::CorrelationId,
    error::{ApiError, ErrorKind},
    planning::{self, NO_STORE, approval_id as record_id, caller, observed},
};

/// Planning without an explicit mode is a startup error, so omitting a variable cannot turn
/// enforcement off.
fn enforced(planning: bool, mode: Option<&str>, policy: bool) -> Result<bool, &'static str> {
    match (planning, mode, policy) {
        (false, None, false) | (true, Some("legacy-ungoverned"), false) => Ok(false),
        (true, Some("enforced"), true) => Ok(true),
        (true, Some("enforced"), false) => {
            Err("GOVERNANCE_MODE=enforced requires GOVERNANCE_POLICY")
        }
        (true, _, _) => Err("Set GOVERNANCE_MODE to enforced or legacy-ungoverned"),
        (false, _, _) => Err("Governance settings require Azure planning configuration"),
    }
}

pub fn governor_from_env(planning: bool) -> Result<Option<Governor>, &'static str> {
    let mode = std::env::var("GOVERNANCE_MODE").ok();
    let policy = std::env::var_os("GOVERNANCE_POLICY").is_some();
    if !enforced(planning, mode.as_deref(), policy)? {
        return Ok(None);
    }
    let bytes = auth::configured_file("GOVERNANCE_POLICY", MAX_BUNDLE_BYTES)?;
    Bundle::parse(&bytes)
        .map(|bundle| Some(Governor::new(bundle)))
        .map_err(|_| "Invalid governance policy bundle")
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/v1/workloads/{name}/azure-plans/{plan_id}/policy-evaluations",
            post(evaluate),
        )
        .route("/v1/workloads/{name}/policy-evaluations", get(evaluations))
        .route(
            "/v1/workloads/{name}/policy-evaluations/{id}",
            get(evaluation),
        )
        .route(
            "/v1/workloads/{name}/policy-exceptions",
            get(exceptions).post(request_exception),
        )
        .route(
            "/v1/workloads/{name}/policy-exceptions/{id}",
            get(exception),
        )
        .route(
            "/v1/workloads/{name}/policy-exceptions/{id}/decision",
            post(decide),
        )
        .route("/v1/workloads/{name}/evidence", get(workload_evidence))
        .route("/v1/workloads/{name}/costs", get(workload_costs))
        .route("/v1/workloads/{name}/budgets", get(workload_budgets))
        .route("/v1/teams/{team}/costs", get(team_costs))
        .route("/v1/teams/{team}/budgets", get(team_budgets))
        .route("/v1/audit/evidence", get(all_evidence))
        .route("/v1/audit/controls", get(controls))
        .route("/v1/audit/costs", get(all_costs))
        .route("/v1/audit/budgets", get(all_budgets))
}

type NamePath = Result<Path<String>, PathRejection>;
type RecordPath = Result<Path<(String, String)>, PathRejection>;

fn name(path: NamePath, id: CorrelationId) -> Result<Slug, ApiError> {
    let Path(name) = path.map_err(|_| id.error(ErrorKind::InvalidName))?;
    auth::workload_name(name, id)
}

fn record(path: RecordPath, id: CorrelationId) -> Result<(Slug, Uuid), ApiError> {
    let Path((name, record)) = path.map_err(|_| id.error(ErrorKind::InvalidGovernanceRequest))?;
    Ok((auth::workload_name(name, id)?, record_id(&record, id)?))
}

fn fail(id: CorrelationId) -> impl Fn(PlanError) -> ApiError {
    move |error| id.error(error.into())
}

/// Every route in this module needs an authenticated principal. Trusted-local callers get none.
fn principal(
    actor: &Actor,
    permission: Permission,
    owner: Option<&Slug>,
    id: CorrelationId,
) -> Result<Principal, ApiError> {
    auth::require(actor, permission, owner, id)?;
    match actor {
        Actor::Authenticated(principal) => Ok(principal.clone()),
        Actor::Local => Err(id.error(ErrorKind::Forbidden)),
    }
}

fn service<'a>(
    state: &'a AppState,
    actor: &'a Actor,
    permission: Permission,
    id: CorrelationId,
) -> Result<(&'a Planning<Postgres>, &'a Principal), ApiError> {
    planning::access(state, actor, permission, id)
}

fn teams(principal: &Principal) -> Vec<String> {
    principal.teams.iter().map(Slug::to_string).collect()
}

/// Requires the permission for the workload's current owner. Rows are filtered by recorded owner too.
async fn workload_reader(
    state: &AppState,
    actor: &Actor,
    permission: Permission,
    name: &Slug,
    id: CorrelationId,
) -> Result<Vec<String>, ApiError> {
    principal(actor, permission, None, id)?;
    let workload = state
        .queries
        .get(name.to_string())
        .await
        .map_err(|error| id.error(error.into()))?;
    Ok(teams(&principal(
        actor,
        permission,
        Some(&workload.owner),
        id,
    )?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageQuery {
    after: Option<i64>,
    limit: Option<u16>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CostPage {
    billing_period: String,
    after: Option<i64>,
    limit: Option<u16>,
}

fn bounds(
    after: Option<i64>,
    limit: Option<u16>,
    id: CorrelationId,
) -> Result<(i64, PageSize), ApiError> {
    let invalid = || id.error(ErrorKind::InvalidGovernancePage);
    let after = after.unwrap_or(0);
    let size = PageSize::new(limit.unwrap_or(20)).ok_or_else(invalid)?;
    if after < 0 {
        return Err(invalid());
    }
    Ok((after, size))
}

fn page(
    query: Result<Query<PageQuery>, QueryRejection>,
    id: CorrelationId,
) -> Result<(i64, PageSize), ApiError> {
    let Query(query) = query.map_err(|_| id.error(ErrorKind::InvalidGovernancePage))?;
    bounds(query.after, query.limit, id)
}

fn render<T>(
    mut rows: Vec<T>,
    size: PageSize,
    cursor: impl Fn(&T) -> i64,
    item: impl Fn(T) -> Value,
) -> impl IntoResponse {
    let more = rows.len() > size.limit();
    rows.truncate(size.limit());
    let next = rows.last().filter(|_| more).map(cursor);
    let items = rows.into_iter().map(item).collect::<Vec<_>>();
    (NO_STORE, Json(json!({"items": items, "next_after": next})))
}

async fn evaluate(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: RecordPath,
) -> Result<impl IntoResponse, ApiError> {
    let (service, principal) = service(&state, &actor, Permission::PolicyEvaluator, id)?;
    let Path((name, plan)) = path.map_err(|_| id.error(ErrorKind::InvalidGovernanceRequest))?;
    let name = auth::workload_name(name, id)?;
    planning::plan_id(&plan, id)?;
    let evaluation = observed(
        &state,
        GovernanceOperation::PolicyEvaluate,
        service.evaluate(&name, caller(principal, id), &plan),
    )
    .await
    .map_err(fail(id))?;
    let allowed = evaluation.decision == GateDecision::Allowed;
    state.database.metrics().decision(allowed);
    Ok((StatusCode::CREATED, NO_STORE, Json(evaluation)))
}

async fn evaluation(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: RecordPath,
) -> Result<impl IntoResponse, ApiError> {
    let (service, principal) = service(&state, &actor, Permission::GovernanceReader, id)?;
    let (name, record) = record(path, id)?;
    let evaluation = service
        .evaluation(&name, caller(principal, id), record)
        .await
        .map_err(fail(id))?;
    Ok((NO_STORE, Json(evaluation)))
}

async fn evaluations(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: NamePath,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let name = name(path, id)?;
    let teams = workload_reader(&state, &actor, Permission::GovernanceReader, &name, id).await?;
    let (after, size) = page(query, id)?;
    let rows = state
        .database
        .evaluations(name.as_str(), &teams, Page { after, size })
        .await
        .map_err(fail(id))?;
    Ok(render(rows, size, |row| row.sequence, |row| json!(row)))
}

fn render_exception(record: &ExceptionRecord, status: ExceptionStatus) -> Value {
    json!({
        "exception": record.request, "status": StatusName::from(status),
        "local_exception_only": true,
        "review": record.review.as_ref().map(|(review, decided)| json!({
            "outcome": match review { Review::Approved => "approved", Review::Rejected => "rejected" },
            "actor": decided.actor, "reason": decided.reason, "decided_at_ms": decided.decided_at_ms,
            "correlation_id": decided.correlation_id,
        })),
        "revocation": record.revocation,
    })
}

async fn request_exception(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: NamePath,
    body: Result<Json<ExceptionRequest>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let (service, principal) = service(&state, &actor, Permission::ExceptionRequester, id)?;
    let name = name(path, id)?;
    let request = planning::body(body, id)?;
    planning::plan_id(&request.plan_id, id)?;
    let exception = observed(
        &state,
        GovernanceOperation::ExceptionRequest,
        service.request_exception(&name, caller(principal, id), request),
    )
    .await
    .map_err(fail(id))?;
    state.database.metrics().exception_transition("requested");
    Ok((StatusCode::CREATED, NO_STORE, Json(exception)))
}

async fn exception(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: RecordPath,
) -> Result<impl IntoResponse, ApiError> {
    let (service, principal) = service(&state, &actor, Permission::GovernanceReader, id)?;
    let (name, record) = record(path, id)?;
    let (record, status) = service
        .exception(&name, caller(principal, id), record)
        .await
        .map_err(fail(id))?;
    Ok((NO_STORE, Json(render_exception(&record, status))))
}

async fn exceptions(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: NamePath,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let name = name(path, id)?;
    let teams = workload_reader(&state, &actor, Permission::GovernanceReader, &name, id).await?;
    let (after, size) = page(query, id)?;
    let rows = state
        .database
        .exception_page(name.as_str(), &teams, Page { after, size })
        .await
        .map_err(fail(id))?;
    Ok(render(
        rows,
        size,
        |row| row.sequence,
        |row| render_exception(&row.record, row.status),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DecisionName {
    Approve,
    Reject,
    Revoke,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionRequest {
    decision: DecisionName,
    reason: String,
}

async fn decide(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: RecordPath,
    body: Result<Json<DecisionRequest>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let (service, principal) = service(&state, &actor, Permission::ExceptionApprover, id)?;
    let (name, record) = record(path, id)?;
    let request = planning::body(body, id)?;
    let (decision, transition) = match request.decision {
        DecisionName::Approve => (Decision::Approve, "approved"),
        DecisionName::Reject => (Decision::Reject, "rejected"),
        DecisionName::Revoke => (Decision::Revoke, "revoked"),
    };
    let decide = service.decide_exception(
        &name,
        caller(principal, id),
        record,
        decision,
        &request.reason,
    );
    let (record, status) = observed(&state, GovernanceOperation::ExceptionDecide, decide)
        .await
        .map_err(fail(id))?;
    state.database.metrics().exception_transition(transition);
    Ok((NO_STORE, Json(render_exception(&record, status))))
}

async fn workload_evidence(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: NamePath,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let name = name(path, id)?;
    let teams = workload_reader(&state, &actor, Permission::GovernanceReader, &name, id).await?;
    let scope = EvidenceScope::Workload {
        name: name.as_str(),
        teams,
    };
    evidence_page(&state, scope, query, id).await
}

async fn all_evidence(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    principal(&actor, Permission::Auditor, None, id)?;
    evidence_page(&state, EvidenceScope::All, query, id).await
}

async fn evidence_page(
    state: &AppState,
    scope: EvidenceScope<'_>,
    query: Result<Query<PageQuery>, QueryRejection>,
    id: CorrelationId,
) -> Result<impl IntoResponse + use<>, ApiError> {
    let (after, size) = page(query, id)?;
    let rows = state
        .database
        .evidence(scope, after, size)
        .await
        .map_err(fail(id))?;
    Ok(render(rows, size, |row| row.sequence, |row| json!(row)))
}

async fn controls(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
) -> Result<impl IntoResponse, ApiError> {
    principal(&actor, Permission::Auditor, None, id)?;
    let through = state.database.evidence_cut().await.map_err(fail(id))?;
    let inventory = state
        .database
        .evidence_inventory(through)
        .await
        .map_err(fail(id))?;
    let report = ControlReport::build(&inventory, through).map_err(fail(id))?;
    Ok((NO_STORE, Json(report)))
}

async fn costs(
    state: &AppState,
    query: Result<Query<CostPage>, QueryRejection>,
    workload: Option<&str>,
    teams: Option<&[String]>,
    id: CorrelationId,
) -> Result<impl IntoResponse + use<>, ApiError> {
    let Query(query) = query.map_err(|_| id.error(ErrorKind::InvalidGovernancePage))?;
    let period: BillingPeriod = query
        .billing_period
        .parse()
        .map_err(|_| id.error(ErrorKind::InvalidGovernancePage))?;
    let (after, size) = bounds(query.after, query.limit, id)?;
    let rows = state
        .database
        .cost_summary(CostQuery {
            period,
            workload,
            teams,
            after,
            limit: size.with_lookahead(),
        })
        .await
        .map_err(|_| id.error(ErrorKind::Internal))?;
    // A cursor is a position. The largest one has no position behind it.
    let rows = rows
        .into_iter()
        .zip(1..)
        .map(|(row, index)| (row, after.saturating_add(index)))
        .collect();
    Ok(render(
        rows,
        size,
        |(_, position)| *position,
        |(row, _)| json!(row),
    ))
}

async fn workload_costs(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: NamePath,
    query: Result<Query<CostPage>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let name = name(path, id)?;
    let teams = workload_reader(&state, &actor, Permission::CostReader, &name, id).await?;
    costs(&state, query, Some(name.as_str()), Some(&teams), id).await
}

async fn team_costs(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: NamePath,
    query: Result<Query<CostPage>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let team = name(path, id)?;
    principal(&actor, Permission::CostReader, Some(&team), id)?;
    costs(&state, query, None, Some(&[team.to_string()]), id).await
}

async fn all_costs(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    query: Result<Query<CostPage>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    principal(&actor, Permission::Auditor, None, id)?;
    costs(&state, query, None, None, id).await
}

async fn budgets(
    state: &AppState,
    scope: BudgetQuery<'_>,
    query: Result<Query<PageQuery>, QueryRejection>,
    id: CorrelationId,
) -> Result<impl IntoResponse + use<>, ApiError> {
    let (after, size) = page(query, id)?;
    let rows = state
        .database
        .budget_evaluations(scope, after, size.with_lookahead())
        .await
        .map_err(|_| id.error(ErrorKind::Internal))?;
    Ok(render(rows, size, |row| row.sequence, |row| json!(row)))
}

async fn workload_budgets(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: NamePath,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let name = name(path, id)?;
    let teams = workload_reader(&state, &actor, Permission::CostReader, &name, id).await?;
    let scope = BudgetQuery::Workload(name.as_str(), &teams);
    budgets(&state, scope, query, id).await
}

async fn team_budgets(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: NamePath,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let team = name(path, id)?;
    principal(&actor, Permission::CostReader, Some(&team), id)?;
    budgets(&state, BudgetQuery::Team(team.as_str()), query, id).await
}

async fn all_budgets(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    principal(&actor, Permission::Auditor, None, id)?;
    budgets(&state, BudgetQuery::All, query, id).await
}

#[cfg(test)]
mod tests {
    use super::enforced;

    #[test]
    fn governance_mode_must_be_explicit_and_consistent() {
        assert_eq!(enforced(false, None, false), Ok(false));
        assert_eq!(enforced(true, Some("legacy-ungoverned"), false), Ok(false));
        assert_eq!(enforced(true, Some("enforced"), true), Ok(true));
        for (planning, mode, policy) in [
            (true, None, false),
            (true, None, true),
            (true, Some(""), true),
            (true, Some("disabled"), false),
            (true, Some("enforced"), false),
            (true, Some("legacy-ungoverned"), true),
            (false, Some("enforced"), true),
            (false, None, true),
        ] {
            let result = enforced(planning, mode, policy);
            assert!(result.is_err(), "{planning} {mode:?} {policy}");
        }
    }
}
