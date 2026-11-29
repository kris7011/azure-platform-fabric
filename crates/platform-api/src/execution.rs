use std::sync::Arc;

use axum::{
    Extension, Json,
    extract::{
        Path, Query, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::header,
    response::IntoResponse,
};
use platform_application::access::{Actor, Permission};
use platform_application::execution::queries::{ExecutionReader, JobDetails, PageSize};
use platform_domain::Slug;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    AppState, auth,
    correlation::{CorrelationId, hyphenated_uuid},
    error::{ApiError, ErrorKind},
};

type JobPath = Result<Path<String>, PathRejection>;

fn name(path: JobPath, correlation: CorrelationId) -> Result<Slug, ApiError> {
    let Path(name) = path.map_err(|_| correlation.error(ErrorKind::InvalidName))?;
    Slug::parse(name).map_err(|_| correlation.error(ErrorKind::InvalidName))
}

fn job_id(path: JobPath, correlation: CorrelationId) -> Result<Uuid, ApiError> {
    path.ok()
        .and_then(|Path(value)| parse_id(&value))
        .ok_or_else(|| correlation.error(ErrorKind::InvalidJobId))
}

fn parse_id(value: &str) -> Option<Uuid> {
    hyphenated_uuid(value).filter(|id| !id.is_nil())
}

fn response(body: Value) -> impl IntoResponse {
    ([(header::CACHE_CONTROL, "no-store")], Json(body))
}

fn render_job(job: JobDetails) -> Value {
    json!({
        "job_id": job.job_id.to_string(), "source_event_id": job.source_event_id.to_string(),
        "stream_id": job.stream_id, "stream_version": job.stream_version,
        "command_id": job.command_id.to_string(), "correlation_id": job.correlation_id.to_string(),
        "handler": job.handler, "handler_schema_version": job.schema_version, "state": job.state,
        "attempt_count": job.attempt_count, "max_attempts": job.max_attempts, "attempt_limit": job.attempt_limit,
        "eligible_at_ms": job.eligible_at_ms, "created_at_ms": job.created_at_ms, "updated_at_ms": job.updated_at_ms,
        "completed_at_ms": job.completed_at_ms, "error_class": job.error_class,
        "lease": job.lease_owner.map(|owner| json!({"worker_id": owner.to_string(), "generation": job.attempt_count, "expires_at_ms": job.lease_expires_at_ms})),
        "result": job.result.map(|result| json!({"disposition": result.disposition, "owner": result.owner, "environment": result.environment})),
    })
}

pub(super) async fn status(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: JobPath,
) -> Result<impl IntoResponse, ApiError> {
    let name = name(path, id)?;
    auth::require_reader(&state, &actor, &name, id).await?;
    let execution = state
        .database
        .workload_execution(&name)
        .await
        .map_err(|_| id.error(ErrorKind::Internal))?
        .ok_or_else(|| id.error(ErrorKind::WorkloadNotFound))?;
    Ok(response(json!({
        "stream_id": name.as_str(), "intent_version": execution.intent_version, "state": execution.state,
        "message_id": execution.message_id.map(|id| id.to_string()), "job_id": execution.job_id.map(|id| id.to_string()),
        "desired_state": execution.desired_state.map(|state| json!({"stream_version": state.version,
            "job_id": state.job_id.to_string(), "owner": state.owner, "environment": state.environment})),
    })))
}

pub(super) async fn job(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: JobPath,
) -> Result<impl IntoResponse, ApiError> {
    auth::require(&actor, Permission::Reader, None, id)?;
    let job = state
        .database
        .job(job_id(path, id)?)
        .await
        .map_err(|_| id.error(ErrorKind::Internal))?
        .ok_or_else(|| id.error(ErrorKind::JobNotFound))?;
    auth::require_reader(
        &state,
        &actor,
        &auth::workload_name(job.stream_id.clone(), id)?,
        id,
    )
    .await?;
    Ok(response(render_job(job)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkloadPage {
    after_version: Option<i64>,
    limit: Option<u16>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AttemptPage {
    after_generation: Option<i64>,
    limit: Option<u16>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DeadPage {
    after_id: Option<String>,
    limit: Option<u16>,
}

fn size(limit: Option<u16>, id: CorrelationId) -> Result<PageSize, ApiError> {
    PageSize::new(limit.unwrap_or(20)).ok_or_else(|| id.error(ErrorKind::InvalidExecutionPage))
}

fn cursor(cursor: Option<i64>, id: CorrelationId) -> Result<i64, ApiError> {
    let cursor = cursor.unwrap_or(0);
    if cursor < 0 {
        return Err(id.error(ErrorKind::InvalidExecutionPage));
    }
    Ok(cursor)
}

fn page<T, C>(
    mut rows: Vec<T>,
    size: PageSize,
    cursor: impl FnOnce(&T) -> C,
) -> (Vec<T>, Option<C>) {
    let next = (rows.len() > size.limit()).then(|| cursor(&rows[size.limit() - 1]));
    rows.truncate(size.limit());
    (rows, next)
}

pub(super) async fn workload_jobs(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: JobPath,
    parameters: Result<Query<WorkloadPage>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let name = name(path, id)?;
    let Query(parameters) = parameters.map_err(|_| id.error(ErrorKind::InvalidExecutionPage))?;
    let (size, after) = (
        size(parameters.limit, id)?,
        cursor(parameters.after_version, id)?,
    );
    auth::require_reader(&state, &actor, &name, id).await?;
    state
        .queries
        .get(name.to_string())
        .await
        .map_err(|error| id.error(error.into()))?;
    let jobs = state
        .database
        .workload_jobs(&name, after, size)
        .await
        .map_err(|_| id.error(ErrorKind::Internal))?;
    let (jobs, next) = page(jobs, size, |job| job.stream_version);
    Ok(response(
        json!({"jobs": jobs.into_iter().map(render_job).collect::<Vec<_>>(), "next_after_version": next}),
    ))
}

pub(super) async fn attempts(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: JobPath,
    parameters: Result<Query<AttemptPage>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    auth::require(&actor, Permission::Reader, None, id)?;
    let job_id = job_id(path, id)?;
    let Query(parameters) = parameters.map_err(|_| id.error(ErrorKind::InvalidExecutionPage))?;
    let (size, after) = (
        size(parameters.limit, id)?,
        cursor(parameters.after_generation, id)?,
    );
    let job = state
        .database
        .job(job_id)
        .await
        .map_err(|_| id.error(ErrorKind::Internal))?
        .ok_or_else(|| id.error(ErrorKind::JobNotFound))?;
    auth::require_reader(&state, &actor, &auth::workload_name(job.stream_id, id)?, id).await?;
    let attempts = state
        .database
        .attempts(job_id, after, size)
        .await
        .map_err(|_| id.error(ErrorKind::Internal))?;
    let (attempts, next) = page(attempts, size, |attempt| attempt.generation);
    let attempts: Vec<_> = attempts.into_iter().map(|attempt| json!({ "generation": attempt.generation,
        "worker_id": attempt.worker_id.to_string(), "outcome": attempt.outcome, "error_class": attempt.error_class,
        "started_at_ms": attempt.started_at_ms, "ended_at_ms": attempt.ended_at_ms,
    })).collect();
    Ok(response(
        json!({"attempts": attempts, "next_after_generation": next}),
    ))
}

pub(super) async fn dead_letters(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    parameters: Result<Query<DeadPage>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    auth::require(&actor, Permission::Operator, None, id)?;
    let Query(parameters) = parameters.map_err(|_| id.error(ErrorKind::InvalidExecutionPage))?;
    let after = match parameters.after_id {
        Some(value) => parse_id(&value).ok_or_else(|| id.error(ErrorKind::InvalidExecutionPage))?,
        None => Uuid::nil(),
    };
    let size = size(parameters.limit, id)?;
    let jobs = state
        .database
        .dead_letters(after, size)
        .await
        .map_err(|_| id.error(ErrorKind::Internal))?;
    let (jobs, next) = page(jobs, size, |job| job.job_id.to_string());
    Ok(response(
        json!({"jobs": jobs.into_iter().map(render_job).collect::<Vec<_>>(), "next_after_id": next}),
    ))
}
