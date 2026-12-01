use std::sync::Arc;

use axum::{
    Extension, Json, RequestExt,
    body::Bytes,
    extract::{Path, Query, Request, State, rejection::PathRejection, rejection::QueryRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use platform_application::{
    CommandIdentity, CommandOutcome, EventPageRequest, EventRecord,
    access::{Actor, Permission},
};
use platform_domain::{EventKind, Manifest, Workload};
use serde::{Deserialize, Serialize};
use tracing::Instrument;

use crate::{
    AppState, WorkloadResponse, auth, command_span,
    correlation::{CorrelationId, hyphenated_uuid, single_header},
    error::{ApiError, ErrorKind},
    manifest,
};

const COMMAND_ID: &str = "x-command-id";
const EXPECTED_VERSION: &str = "x-expected-stream-version";
const NO_STORE: [(header::HeaderName, &str); 1] = [(header::CACHE_CONTROL, "no-store")];

#[derive(Serialize)]
struct ManifestResponse {
    stream_version: i64,
    manifest: ManifestDocument,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ManifestDocument {
    api_version: &'static str,
    kind: &'static str,
    metadata: WorkloadResponse,
    spec: ManifestSpec,
}

#[derive(Serialize)]
struct ManifestSpec {
    environment: &'static str,
}

impl ManifestResponse {
    fn new(manifest: Manifest, stream_version: i64) -> Self {
        Self {
            stream_version,
            manifest: manifest_document(manifest),
        }
    }
}

pub(super) fn manifest_document(manifest: Manifest) -> ManifestDocument {
    ManifestDocument {
        api_version: manifest::API_VERSION,
        kind: manifest::KIND,
        metadata: manifest.workload.into(),
        spec: ManifestSpec {
            environment: manifest.environment.as_str(),
        },
    }
}

async fn parse_command(
    request: Request,
    correlation: CorrelationId,
) -> Result<(Manifest, CommandIdentity), ApiError> {
    let headers = request.headers();
    if !single_header(headers, header::CONTENT_TYPE.as_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("application/yaml"))
    {
        return Err(correlation.error(ErrorKind::YamlMediaType));
    }
    let command_id = single_header(headers, COMMAND_ID)
        .and_then(hyphenated_uuid)
        .filter(|id| !id.is_nil())
        .ok_or_else(|| correlation.error(ErrorKind::InvalidCommandId))?;
    let body = request.extract::<Bytes, _>().await.map_err(|error| {
        correlation.error(if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ErrorKind::PayloadTooLarge
        } else {
            ErrorKind::InvalidYaml("The YAML request body could not be read.")
        })
    })?;
    let manifest = manifest::parse(&body).map_err(|error| correlation.error(error))?;
    Ok((
        manifest,
        CommandIdentity {
            command_id,
            correlation_id: correlation.value(),
        },
    ))
}

fn expected_version(headers: &HeaderMap) -> Option<i64> {
    let value = single_header(headers, EXPECTED_VERSION)?;
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse::<i64>().ok().filter(|version| *version > 0)
}

fn command_response(
    outcome: CommandOutcome,
    status: StatusCode,
    id: CorrelationId,
) -> Result<Response, ApiError> {
    let record = outcome.record;
    let location = format!("/v1/workloads/{}/manifest", record.stream_id);
    let environment = record
        .event
        .environment()
        .ok_or_else(|| id.error(ErrorKind::Internal))?;
    let body = ManifestResponse::new(
        Manifest {
            workload: Workload {
                name: record.stream_id,
                owner: record.event.owner().clone(),
            },
            environment,
        },
        record.stream_version,
    );
    let replay = if outcome.replayed { "true" } else { "false" };
    let mut response = (
        status,
        NO_STORE,
        [("idempotency-replayed", replay)],
        Json(body),
    )
        .into_response();
    if status == StatusCode::CREATED {
        response.headers_mut().insert(
            header::LOCATION,
            location.parse().expect("slug forms a valid location"),
        );
    }
    Ok(response)
}

pub(super) async fn submit(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    request: Request,
) -> Result<Response, ApiError> {
    auth::require(&actor, Permission::Contributor, None, id)?;
    if request.headers().contains_key(EXPECTED_VERSION) {
        return Err(id.error(ErrorKind::InvalidExpectedVersion));
    }
    let (manifest, identity) = parse_command(request, id).await?;
    let result = auth::workload_writer(&state, &actor, &manifest.workload.owner, id)?
        .submit(manifest, identity)
        .instrument(command_span("submit"))
        .await;
    state.database.metrics().command("submit", &result);
    let outcome = result.map_err(|error| id.error(error.into()))?;
    command_response(outcome, StatusCode::CREATED, id)
}

pub(super) async fn update(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Response, ApiError> {
    auth::require(&actor, Permission::Contributor, None, id)?;
    let Path(name) = path.map_err(|_| id.error(ErrorKind::InvalidName))?;
    let version = expected_version(request.headers())
        .ok_or_else(|| id.error(ErrorKind::InvalidExpectedVersion))?;
    let (manifest, identity) = parse_command(request, id).await?;
    let result = auth::workload_writer(&state, &actor, &manifest.workload.owner, id)?
        .update(name, manifest, version, identity)
        .instrument(command_span("update"))
        .await;
    state.database.metrics().command("update", &result);
    let outcome = result.map_err(|error| id.error(error.into()))?;
    command_response(outcome, StatusCode::OK, id)
}

pub(super) async fn get_manifest(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let Path(name) = path.map_err(|_| id.error(ErrorKind::InvalidName))?;
    auth::require_reader(&state, &actor, &auth::workload_name(name.clone(), id)?, id).await?;
    let (manifest, version) = state
        .queries
        .manifest(name)
        .await
        .map_err(|error| id.error(error.into()))?;
    Ok((NO_STORE, Json(ManifestResponse::new(manifest, version))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HistoryParams {
    after_version: Option<i64>,
    limit: Option<u16>,
}

#[derive(Serialize)]
struct HistoryResponse {
    events: Vec<HistoryEvent>,
    next_after_version: Option<i64>,
}

#[derive(Serialize)]
struct HistoryEvent {
    event_id: String,
    stream_id: String,
    stream_version: i64,
    event_type: &'static str,
    event_schema_version: i16,
    timestamp_unix_ms: i64,
    command_id: String,
    correlation_id: String,
    payload: HistoryPayload,
}

#[derive(Serialize)]
struct HistoryPayload {
    owner: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    environment: Option<&'static str>,
}

impl From<EventRecord> for HistoryEvent {
    fn from(record: EventRecord) -> Self {
        Self {
            event_id: record.event_id.to_string(),
            stream_id: record.stream_id.to_string(),
            stream_version: record.stream_version,
            event_type: record.event.kind().as_str(),
            event_schema_version: EventKind::SCHEMA_VERSION,
            timestamp_unix_ms: record.timestamp_unix_ms,
            command_id: record.command_id.to_string(),
            correlation_id: record.correlation_id.to_string(),
            payload: HistoryPayload {
                owner: record.event.owner().to_string(),
                environment: record.event.environment().map(|value| value.as_str()),
            },
        }
    }
}

pub(super) async fn history(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
    params: Result<Query<HistoryParams>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let Path(name) = path.map_err(|_| id.error(ErrorKind::InvalidName))?;
    let Query(params) = params.map_err(|_| id.error(ErrorKind::InvalidPage))?;
    let page = EventPageRequest::new(
        params.after_version.unwrap_or(0),
        params.limit.unwrap_or(20),
    )
    .map_err(|error| id.error(error.into()))?;
    auth::require_reader(&state, &actor, &auth::workload_name(name.clone(), id)?, id).await?;
    let history = state
        .queries
        .history(name, page)
        .await
        .map_err(|error| id.error(error.into()))?;
    Ok((
        NO_STORE,
        Json(HistoryResponse {
            events: history.events.into_iter().map(HistoryEvent::from).collect(),
            next_after_version: history.next_after_version,
        }),
    ))
}
