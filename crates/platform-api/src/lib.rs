mod correlation;
mod error;
mod execution;
mod intent;
mod manifest;

use std::{sync::Arc, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection, rejection::PathRejection},
    http::{StatusCode, header},
    middleware,
    response::IntoResponse,
    routing::{get, post},
};
use correlation::{CorrelationId, correlate};
use error::{ApiError, ErrorKind};
use platform_application::{WorkloadCommands, WorkloadQueries};
use platform_domain::Workload;
use platform_infrastructure::postgres::Postgres;
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

struct AppState {
    commands: WorkloadCommands<Postgres>,
    queries: WorkloadQueries<Postgres>,
    database: Postgres,
    readiness_timeout: Duration,
}

pub fn app(database: Postgres, readiness_timeout: Duration) -> Router {
    let state = Arc::new(AppState {
        commands: WorkloadCommands::new(database.clone()),
        queries: WorkloadQueries::new(database.clone()),
        database,
        readiness_timeout,
    });

    Router::new()
        .route("/health/live", get(live))
        .route("/health/ready", get(ready))
        .route("/v1/workloads", post(register))
        .route("/v1/workloads/{name}", get(get_workload))
        .route("/v1/workload-manifests", post(intent::submit))
        .route(
            "/v1/workloads/{name}/manifest",
            get(intent::get_manifest).put(intent::update),
        )
        .route("/v1/workloads/{name}/events", get(intent::history))
        .route("/v1/workloads/{name}/execution", get(execution::status))
        .route("/v1/workloads/{name}/jobs", get(execution::workload_jobs))
        .route("/v1/jobs/dead-letter", get(execution::dead_letters))
        .route("/v1/jobs/{id}", get(execution::job))
        .route("/v1/jobs/{id}/attempts", get(execution::attempts))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(DefaultBodyLimit::max(4 * 1024))
        .layer(middleware::from_fn(correlate))
        .with_state(state)
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

async fn live() -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(Health { status: "live" }),
    )
}

async fn ready(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
) -> Result<impl IntoResponse, ApiError> {
    if !matches!(
        timeout(state.readiness_timeout, state.database.ping()).await,
        Ok(Ok(()))
    ) {
        return Err(id.error(ErrorKind::NotReady));
    }

    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(Health { status: "ready" }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterWorkload {
    name: String,
    owner: String,
}

#[derive(Serialize)]
struct WorkloadResponse {
    name: String,
    owner: String,
}

impl From<Workload> for WorkloadResponse {
    fn from(workload: Workload) -> Self {
        Self {
            name: workload.name.to_string(),
            owner: workload.owner.to_string(),
        }
    }
}

async fn register(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    payload: Result<Json<RegisterWorkload>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let Json(input) = payload.map_err(|rejection| id.error(ErrorKind::from(rejection)))?;
    let workload = state
        .commands
        .register(input.name, input.owner, id.value())
        .await
        .map_err(|error| id.error(ErrorKind::from(error)))?;
    let location = format!("/v1/workloads/{}", workload.name);

    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(WorkloadResponse::from(workload)),
    ))
}

async fn get_workload(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<WorkloadResponse>, ApiError> {
    let Path(name) = path.map_err(|_| id.error(ErrorKind::InvalidName))?;
    let workload = state
        .queries
        .get(name)
        .await
        .map_err(|error| id.error(ErrorKind::from(error)))?;
    Ok(Json(WorkloadResponse::from(workload)))
}

async fn not_found(Extension(id): Extension<CorrelationId>) -> ApiError {
    id.error(ErrorKind::RouteNotFound)
}

async fn method_not_allowed(Extension(id): Extension<CorrelationId>) -> ApiError {
    id.error(ErrorKind::MethodNotAllowed)
}
