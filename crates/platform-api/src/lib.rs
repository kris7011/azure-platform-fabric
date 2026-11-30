pub mod admin;
mod auth;
mod correlation;
mod error;
mod execution;
mod governance;
mod intent;
mod manifest;
mod planning;

pub use auth::AuthMode;
pub use governance::governor_from_env;
pub use planning::planner_from_env;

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
use platform_application::{
    WorkloadCommands, WorkloadQueries,
    access::{Actor, Permission},
    governance::Governor,
    planning::{Planner, Planning},
};
use platform_domain::{Slug, Workload};
use platform_infrastructure::{
    postgres::Postgres,
    telemetry::{TRACE_TARGET, metrics::Readiness},
};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use tracing::{Instrument, info_span};

struct AppState {
    commands: WorkloadCommands<Postgres>,
    queries: WorkloadQueries<Postgres>,
    database: Postgres,
    readiness_timeout: Duration,
    planning: Option<Planning<Postgres>>,
}

pub fn app(database: Postgres, readiness_timeout: Duration) -> Router {
    configured_app(database, readiness_timeout, AuthMode::TrustedLocal, None)
}

pub fn configured_app(
    database: Postgres,
    readiness_timeout: Duration,
    mode: AuthMode,
    planner: Option<Planner>,
) -> Router {
    governed_app(database, readiness_timeout, mode, planner, None)
}

/// A governor has no effect until its policy bundle is activated in the same database.
pub fn governed_app(
    database: Postgres,
    readiness_timeout: Duration,
    mode: AuthMode,
    planner: Option<Planner>,
    governor: Option<Governor>,
) -> Router {
    let metrics = database.metrics().clone();
    let state = Arc::new(AppState {
        commands: WorkloadCommands::new(database.clone()),
        queries: WorkloadQueries::new(database.clone()),
        planning: planner.map(|planner| Planning::new(database.clone(), planner, governor)),
        database,
        readiness_timeout,
    });

    let protected = Router::new()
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
        .merge(planning::routes())
        .merge(governance::routes())
        .route_layer(middleware::from_fn_with_state(mode, auth::authenticate));
    Router::new()
        .route("/health/live", get(live))
        .route("/health/ready", get(ready))
        .merge(protected)
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(DefaultBodyLimit::max(4 * 1024))
        .layer(middleware::from_fn_with_state(metrics, correlate))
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
    let readiness = match timeout(state.readiness_timeout, state.database.ping()).await {
        Ok(Ok(())) => Readiness::Ready,
        Ok(Err(_)) => Readiness::Unavailable,
        Err(_) => Readiness::Timeout,
    };
    state.database.metrics().readiness(readiness);
    if readiness != Readiness::Ready {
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
    Extension(actor): Extension<Actor>,
    payload: Result<Json<RegisterWorkload>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let Json(input) = payload.map_err(|rejection| id.error(ErrorKind::from(rejection)))?;
    auth::workload_name(input.name.clone(), id)?;
    let owner = Slug::parse(input.owner.clone()).map_err(|_| id.error(ErrorKind::InvalidOwner))?;
    let result = auth::workload_writer(&state, &actor, &owner, id)?
        .register(input.name, input.owner, id.value())
        .instrument(command_span("register"))
        .await;
    state.database.metrics().registration(&result);
    let workload = result.map_err(|error| id.error(ErrorKind::from(error)))?;
    let location = format!("/v1/workloads/{}", workload.name);

    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(WorkloadResponse::from(workload)),
    ))
}

fn command_span(command: &'static str) -> tracing::Span {
    info_span!(target: TRACE_TARGET, "command.execute", command)
}

async fn get_workload(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<WorkloadResponse>, ApiError> {
    let Path(name) = path.map_err(|_| id.error(ErrorKind::InvalidName))?;
    auth::require(&actor, Permission::Reader, None, id)?;
    let workload = state
        .queries
        .get(name)
        .await
        .map_err(|error| id.error(ErrorKind::from(error)))?;
    auth::require(&actor, Permission::Reader, Some(&workload.owner), id)?;
    Ok(Json(WorkloadResponse::from(workload)))
}

async fn not_found(Extension(id): Extension<CorrelationId>) -> ApiError {
    id.error(ErrorKind::RouteNotFound)
}

async fn method_not_allowed(Extension(id): Extension<CorrelationId>) -> ApiError {
    id.error(ErrorKind::MethodNotAllowed)
}
