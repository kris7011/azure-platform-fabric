use std::{sync::Arc, time::Instant};

use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
    response::IntoResponse,
};
use platform_application::{
    access::{Actor, Permission},
    assistance::{Draft, Facts, Issue, Origin, RawFields},
    execution::queries::{ExecutionReader, PageSize},
};
use platform_domain::{Manifest, Slug};
use serde::Deserialize;

use crate::{
    AppState, auth,
    correlation::CorrelationId,
    error::{ApiError, ErrorKind, manifest_issue},
    manifest,
    planning::{self, NO_STORE, approval_id as record_id, caller, plan_id},
};

/// JSON escaping can make a 4 KiB manifest several times longer.
pub(super) const MAX_BODY_BYTES: usize = 32 * 1024;
const MAX_MANIFEST_BYTES: usize = 4 * 1024;
const ATTEMPTS: u16 = 20;

/// Callers name records and never supply their content, except for a manifest draft.
#[derive(Deserialize)]
#[serde(tag = "task", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Task {
    ReviewManifest {
        manifest: String,
    },
    ExplainPlan {
        workload: String,
        plan_id: String,
    },
    ExplainFindings {
        workload: String,
        evaluation_id: String,
    },
    ExplainExecution {
        workload: String,
    },
}

impl Task {
    fn label(&self) -> &'static str {
        match self {
            Self::ReviewManifest { .. } => "review_manifest",
            Self::ExplainPlan { .. } => "explain_plan",
            Self::ExplainFindings { .. } => "explain_findings",
            Self::ExplainExecution { .. } => "explain_execution",
        }
    }
}

pub(super) async fn advise(
    State(state): State<Arc<AppState>>,
    Extension(id): Extension<CorrelationId>,
    Extension(actor): Extension<Actor>,
    body: Result<Json<Task>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let start = Instant::now();
    let assistant = state
        .assistance
        .as_ref()
        .ok_or_else(|| id.error(ErrorKind::AssistanceDisabled))?;
    let Json(task) = body.map_err(|error| {
        id.error(match error.status() {
            StatusCode::PAYLOAD_TOO_LARGE => ErrorKind::AssistanceTooLarge,
            StatusCode::UNSUPPORTED_MEDIA_TYPE => ErrorKind::UnsupportedMediaType,
            _ => ErrorKind::InvalidAssistanceRequest,
        })
    })?;
    let label = task.label();
    let facts = collect(&state, &actor, id, task).await?;
    let result = assistant.advise(&facts).await;
    tracing::info!(
        task = label,
        model_used = result.origin == Origin::Model,
        degraded = result.degraded.is_some(),
        duration_ms = start.elapsed().as_secs_f64() * 1_000.0,
        "assistance completed"
    );
    Ok((NO_STORE, Json(result)))
}

/// Reads each record through the same checks as its own route.
async fn collect(
    state: &AppState,
    actor: &Actor,
    id: CorrelationId,
    task: Task,
) -> Result<Facts, ApiError> {
    match task {
        Task::ReviewManifest { manifest } => {
            auth::require(actor, Permission::Reader, None, id)?;
            if manifest.len() > MAX_MANIFEST_BYTES {
                return Err(id.error(ErrorKind::AssistanceTooLarge));
            }
            draft(state, actor, id, &manifest)
                .await
                .map(Facts::Manifest)
        }
        Task::ExplainPlan { workload, plan_id } => {
            let (service, principal) = planning::access(state, actor, Permission::Reader, id)?;
            let name = auth::workload_name(workload, id)?;
            self::plan_id(&plan_id, id)?;
            let plan = service
                .get(&name, principal, &plan_id)
                .await
                .map_err(|error| id.error(error.into()))?;
            Ok(Facts::Plan(Box::new(plan)))
        }
        Task::ExplainFindings {
            workload,
            evaluation_id,
        } => {
            let (service, principal) =
                planning::access(state, actor, Permission::GovernanceReader, id)?;
            let name = auth::workload_name(workload, id)?;
            let record = record_id(&evaluation_id, id)?;
            let evaluation = service
                .evaluation(&name, caller(principal, id), record)
                .await
                .map_err(|error| id.error(error.into()))?;
            Ok(Facts::Findings(Box::new(evaluation)))
        }
        Task::ExplainExecution { workload } => {
            let name = auth::workload_name(workload, id)?;
            auth::require_reader(state, actor, &name, id).await?;
            execution(state, id, name).await
        }
    }
}

async fn draft(
    state: &AppState,
    actor: &Actor,
    id: CorrelationId,
    source: &str,
) -> Result<Draft, ApiError> {
    let fields = match manifest::fields(source.as_bytes()) {
        Ok(fields) => fields,
        Err(kind) => {
            return Ok(Draft {
                raw: None,
                outcome: Err(issue(kind)),
                current: None,
            });
        }
    };
    let outcome = fields.validate().map_err(issue);
    let current = match &outcome {
        Ok(manifest) => recorded(state, actor, id, manifest).await?,
        Err(_) => None,
    };
    Ok(Draft {
        raw: Some(RawFields {
            name: fields.name,
            owner: fields.owner,
            environment: fields.environment,
        }),
        outcome,
        current,
    })
}

/// A workload that the caller may not read is treated like one that does not exist.
async fn recorded(
    state: &AppState,
    actor: &Actor,
    id: CorrelationId,
    manifest: &Manifest,
) -> Result<Option<Manifest>, ApiError> {
    use platform_application::CatalogError::{ManifestNotFound, NotFound};
    match state
        .queries
        .manifest(manifest.workload.name.to_string())
        .await
    {
        Ok((current, _)) => {
            let readable = actor.allows(Permission::Reader, Some(&current.workload.owner));
            Ok(readable.then_some(current))
        }
        Err(NotFound | ManifestNotFound) => Ok(None),
        Err(error) => Err(id.error(error.into())),
    }
}

fn issue(kind: ErrorKind) -> Issue {
    let (code, message) = manifest_issue(&kind);
    Issue { code, message }
}

async fn execution(state: &AppState, id: CorrelationId, name: Slug) -> Result<Facts, ApiError> {
    let failed = |_| id.error(ErrorKind::Internal);
    let execution = state
        .database
        .workload_execution(&name)
        .await
        .map_err(failed)?
        .ok_or_else(|| id.error(ErrorKind::WorkloadNotFound))?;
    let job = match execution.job_id {
        None => None,
        Some(id) => state.database.job(id).await.map_err(failed)?,
    };
    let attempts = match &job {
        None => Vec::new(),
        Some(job) => {
            let size = PageSize::new(ATTEMPTS).expect("the constant is a valid page size");
            // Generations count from one, and only the newest attempts explain the current state.
            let before = (job.attempt_count - i64::from(ATTEMPTS)).max(0);
            state
                .database
                .attempts(job.job_id, before, size)
                .await
                .map_err(failed)?
        }
    };
    Ok(Facts::Execution {
        workload: name,
        execution,
        job: job.map(Box::new),
        attempts,
    })
}
