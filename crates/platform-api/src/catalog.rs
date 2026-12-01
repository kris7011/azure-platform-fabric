use std::sync::Arc;

use axum::{
    Extension, Json, RequestExt,
    body::Bytes,
    extract::{Query, Request, State, rejection::QueryRejection},
    http::{StatusCode, header},
    response::IntoResponse,
};
use platform_application::{
    CatalogQuery, CatalogReader,
    access::{Actor, Permission},
    execution::queries::PageSize,
};
use platform_domain::{Environment, Slug};
use serde::Deserialize;
use serde_json::json;

use crate::{
    AppState, auth,
    correlation::{CorrelationId, single_header},
    error::{ApiError, ErrorKind},
    intent::manifest_document,
    manifest,
    planning::NO_STORE,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CatalogPage {
    after: Option<String>,
    owner: Option<String>,
    environment: Option<String>,
    limit: Option<u16>,
}

/// Lists workloads. An authenticated caller sees only workloads of its own teams.
pub(super) async fn list(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    page: Result<Query<CatalogPage>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    auth::require(&actor, Permission::Reader, None, id)?;
    let invalid = || id.error(ErrorKind::InvalidCatalogPage);
    let Query(page) = page.map_err(|_| invalid())?;
    let slug = |value: Option<String>| value.map(Slug::parse).transpose().map_err(|_| invalid());
    let (after, owner) = (slug(page.after)?, slug(page.owner)?);
    let environment = page
        .environment
        .map(|value| value.parse::<Environment>())
        .transpose()
        .map_err(|_| invalid())?;
    let size = PageSize::new(page.limit.unwrap_or(20)).ok_or_else(invalid)?;
    let teams: Option<Vec<String>> = match &actor {
        Actor::Local => None,
        Actor::Authenticated(principal) => {
            Some(principal.teams.iter().map(Slug::to_string).collect())
        }
    };
    let mut entries = state
        .database
        .catalog(CatalogQuery {
            teams: teams.as_deref(),
            owner: owner.as_ref(),
            environment,
            after: after.as_ref(),
            size,
        })
        .await
        .map_err(|error| id.error(error.into()))?;
    let more = entries.len() > size.limit();
    entries.truncate(size.limit());
    let next = entries
        .last()
        .filter(|_| more)
        .map(|entry| entry.projected.workload.name.to_string());
    let items: Vec<_> = entries
        .into_iter()
        .map(|entry| {
            let projected = entry.projected;
            json!({
                "name": projected.workload.name.as_str(), "owner": projected.workload.owner.as_str(),
                "environment": projected.environment.map(Environment::as_str),
                "stream_version": projected.stream_version,
                "execution_state": entry.execution_state, "desired_version": entry.desired_version,
            })
        })
        .collect();
    Ok((NO_STORE, Json(json!({"items": items, "next_after": next}))))
}

/// Runs the parser and domain rules of a submission and records nothing. Ownership, concurrency and
/// duplicate names are decided when the manifest is submitted.
pub(super) async fn validate_manifest(
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    request: Request,
) -> Result<impl IntoResponse, ApiError> {
    auth::require(&actor, Permission::Reader, None, id)?;
    if !single_header(request.headers(), header::CONTENT_TYPE.as_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("application/yaml"))
    {
        return Err(id.error(ErrorKind::YamlMediaType));
    }
    let body = request.extract::<Bytes, _>().await.map_err(|error| {
        id.error(if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ErrorKind::PayloadTooLarge
        } else {
            ErrorKind::InvalidYaml("The YAML request body could not be read.")
        })
    })?;
    let parsed = manifest::parse(&body).map_err(|error| id.error(error))?;
    Ok((
        NO_STORE,
        Json(
            json!({"schema_valid": true, "recorded": false, "manifest": manifest_document(parsed)}),
        ),
    ))
}
