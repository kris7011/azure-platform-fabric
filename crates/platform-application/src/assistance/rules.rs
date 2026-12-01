//! The deterministic provider. Equal facts always produce equal advice.

use platform_domain::{Environment, Slug};

use super::{Advice, Draft, Facts, Issue, Point, PointKind, SuggestedManifest, blocking};
use crate::{
    execution::queries::{AttemptDetails, JobDetails, WorkloadExecution},
    governance::{Evaluation, GateDecision, OutcomeName},
    planning::Plan,
};
use PointKind::{NextStep, Observation, Risk, Suggestion};

pub(super) fn advise(facts: &Facts) -> Advice {
    match facts {
        Facts::Manifest(draft) => manifest(draft),
        Facts::Plan(plan) => explain_plan(plan),
        Facts::Findings(evaluation) => findings(evaluation),
        Facts::Execution {
            workload,
            execution,
            job,
            attempts,
        } => explain_execution(workload, execution, job.as_deref(), attempts),
    }
}

fn point(kind: PointKind, text: impl Into<String>) -> Point {
    Point {
        kind,
        text: text.into(),
    }
}

fn manifest(draft: &Draft) -> Advice {
    let manifest = match &draft.outcome {
        Ok(manifest) => manifest,
        Err(issue) => return rejected(draft, *issue),
    };
    let (name, owner) = (&manifest.workload.name, &manifest.workload.owner);
    let mut points = vec![point(
        Observation,
        match manifest.environment {
            Environment::Development => {
                "Development workloads are planned for the development landing zone."
            }
            Environment::Staging => "Staging workloads are planned for the sandbox landing zone.",
            Environment::Production => {
                "Production workloads are planned for the production landing zone."
            }
        },
    )];
    match &draft.current {
        None => points.push(point(
            NextStep,
            "Submit the manifest to record version 1. Submission is refused if the name is taken.",
        )),
        Some(current) if current == manifest => points.push(point(
            Suggestion,
            "The draft equals the recorded manifest. Submitting it would append an event without a change.",
        )),
        Some(current) => {
            if current.workload.owner != *owner {
                points.push(point(
                    Risk,
                    format!(
                        "The owner changes from {} to {owner}. Access and the attribution of later costs follow the owner.",
                        current.workload.owner
                    ),
                ));
            }
            if current.environment != manifest.environment {
                points.push(point(
                    Risk,
                    format!(
                        "The environment changes from {} to {}. Existing plans and approvals stay bound to the earlier version.",
                        current.environment.as_str(),
                        manifest.environment.as_str()
                    ),
                ));
            }
            points.push(point(
                NextStep,
                "Submit with the version you reviewed. If the workload changed meanwhile, the submission is refused.",
            ));
        }
    }
    Advice {
        summary: format!(
            "The draft declares workload {name}, owned by {owner}, in {}. It passed schema validation.",
            manifest.environment.as_str()
        ),
        points,
        suggested_manifest: None,
    }
}

fn rejected(draft: &Draft, issue: Issue) -> Advice {
    let mut points = vec![point(Observation, issue.message)];
    points.push(point(
        NextStep,
        match issue.code {
            "invalid_name" | "invalid_owner" => {
                "Use lowercase letters, digits and single hyphens, with at most 63 characters."
            }
            "invalid_environment" => "Choose development, staging or production.",
            "unsupported_manifest_version" => "Set apiVersion to platform.fabric/v1.",
            "unsupported_manifest_kind" => "Set kind to Workload.",
            "payload_too_large" => "Reduce the document to at most 4096 bytes.",
            _ => "Compare the document with the example. It has apiVersion, kind, metadata with name and owner, and spec with environment.",
        },
    ));
    let suggested_manifest = draft.raw.as_ref().and_then(|raw| {
        Some(SuggestedManifest {
            name: Slug::parse(slugify(&raw.name)).ok()?.to_string(),
            owner: Slug::parse(slugify(&raw.owner)).ok()?.to_string(),
            environment: nearest_environment(&raw.environment)?.as_str(),
        })
    });
    if suggested_manifest.is_some() {
        points.push(point(
            Suggestion,
            "A corrected draft is available. Review every value before you use it.",
        ));
    }
    Advice {
        summary: format!("Validation rejected the draft with {}.", issue.code),
        points,
        suggested_manifest,
    }
}

/// Lowercases and joins alphanumeric runs with single hyphens.
pub(super) fn slugify(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    let joined = lower
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    joined[..joined.len().min(63)]
        .trim_end_matches('-')
        .to_owned()
}

fn nearest_environment(value: &str) -> Option<Environment> {
    match value.trim().to_ascii_lowercase().as_str() {
        "development" | "dev" | "develop" => Some(Environment::Development),
        "staging" | "stage" | "test" | "preview" => Some(Environment::Staging),
        "production" | "prod" => Some(Environment::Production),
        _ => None,
    }
}

fn explain_plan(plan: &Plan) -> Advice {
    let content = &plan.content;
    Advice {
        summary: format!(
            "Offline plan for version {} of {} in the {} landing zone. Nothing has been deployed.",
            content.stream_version, content.workload, content.environment
        ),
        points: vec![
            point(
                Observation,
                format!(
                    "The plan is sealed under {} and fixes the template, the parameters and the deployment scope by digest.",
                    content.contract
                ),
            ),
            point(
                Observation,
                "It is based on a completed local execution receipt of the same version.",
            ),
            point(
                Risk,
                "The plan was compiled offline. Quotas, name availability, provider policy and live state were not checked.",
            ),
            point(
                NextStep,
                "Evaluate the plan against policy. An approval needs a current evaluation and a second person.",
            ),
        ],
        suggested_manifest: None,
    }
}

fn findings(evaluation: &Evaluation) -> Advice {
    let blocked = evaluation.decision == GateDecision::Blocked;
    let mut points: Vec<_> = evaluation
        .findings
        .iter()
        .filter(|finding| {
            matches!(
                finding.outcome,
                OutcomeName::NonCompliant | OutcomeName::Indeterminate | OutcomeName::Exempt
            )
        })
        .take(6)
        .map(|finding| match finding.outcome {
            OutcomeName::Exempt => point(
                Observation,
                format!(
                    "{} on {} is covered by a time-limited local exception.",
                    finding.rule, finding.resource_type
                ),
            ),
            OutcomeName::Indeterminate => point(
                Risk,
                format!(
                    "{} on {} could not be determined: {}.",
                    finding.rule,
                    finding.resource_type,
                    finding.explanation.trim_end_matches('.')
                ),
            ),
            _ => point(
                Risk,
                format!(
                    "{} on {} is violated: {}.",
                    finding.rule,
                    finding.resource_type,
                    finding.explanation.trim_end_matches('.')
                ),
            ),
        })
        .collect();
    points.push(point(
        NextStep,
        if blocked {
            "Correct the template and create a new plan. An exception needs a requester and an independent reviewer."
        } else {
            "An approver can use this evaluation only while the plan is current, the evaluation is recent and the policy is unchanged."
        },
    ));
    points.push(point(
        Observation,
        "This is an offline evaluation of local artifacts. It says nothing about deployed resources.",
    ));
    let summary = if blocked {
        format!(
            "The gate blocks this plan. Findings that block: {}.",
            blocking(evaluation)
        )
    } else {
        "The gate allows this plan under the evaluated policy version.".to_owned()
    };
    Advice {
        summary,
        points,
        suggested_manifest: None,
    }
}

fn explain_execution(
    workload: &Slug,
    execution: &WorkloadExecution,
    job: Option<&JobDetails>,
    attempts: &[AttemptDetails],
) -> Advice {
    let desired = execution.desired_state.as_ref().map(|state| state.version);
    let mut points = Vec::new();
    if let Some(job) = job {
        points.push(point(
            Observation,
            format!(
                "Attempts used: {} of {}.",
                job.attempt_count, job.attempt_limit
            ),
        ));
    }
    let failed = attempts
        .iter()
        .rev()
        .find_map(|attempt| attempt.error_class.as_deref());
    let class = job.and_then(|job| job.error_class.as_deref()).or(failed);
    if let Some(class) = class {
        points.push(point(
            Observation,
            match class {
                "transient_storage" => "The last failure was a storage failure that may pass.",
                "lease_expired" => {
                    "A worker lost its lease before it acknowledged. It stopped, stalled or lost the database."
                }
                "unsupported_handler" => "No installed worker supports this message version.",
                "invalid_intent" => "The stored intent could not be read as a valid manifest.",
                _ => "The handler rejected the intent permanently.",
            },
        ));
    }
    let (summary, next) = match execution.state.as_str() {
        "no_execution" => (
            format!(
                "{workload} has no executable intent. It has no manifest or predates the queue."
            ),
            "Attach a manifest to start an execution.",
        ),
        "accepted" => (
            format!(
                "Intent version {} of {workload} is recorded and waits for dispatch.",
                execution.intent_version
            ),
            "Check that a worker is running. Dispatch continues when one starts.",
        ),
        "pending" => (
            format!(
                "Intent version {} of {workload} is queued.",
                execution.intent_version
            ),
            "Check that a worker is running and that the queue is moving.",
        ),
        "running" => (
            format!(
                "A worker holds the lease for intent version {} of {workload}.",
                execution.intent_version
            ),
            "Wait for the acknowledgement. An expired lease is recovered by another worker.",
        ),
        "retry_scheduled" => (
            format!("The last attempt for {workload} failed and a retry is scheduled."),
            "Wait for the retry. If every attempt fails, the job becomes a dead letter.",
        ),
        "succeeded" => (
            format!(
                "The worker applied intent version {} of {workload} to the local desired state.",
                execution.intent_version
            ),
            "No action is needed. Success describes local desired state and no Azure resource.",
        ),
        "dead_lettered" => (
            format!("The execution of {workload} stopped and needs an operator."),
            "Find the cause, then requeue the job with the local worker command in the dead-letter runbook. It keeps every attempt.",
        ),
        _ => (
            format!("{workload} has an execution state that these rules do not know."),
            "Read the job and its attempts.",
        ),
    };
    if desired != Some(execution.intent_version) && execution.state != "no_execution" {
        points.push(point(
            Observation,
            match desired {
                Some(version) => format!(
                    "Desired state is at version {version} and intent is at version {}.",
                    execution.intent_version
                ),
                None => "No desired state has been applied yet.".to_owned(),
            },
        ));
    }
    points.push(point(NextStep, next));
    Advice {
        summary,
        points,
        suggested_manifest: None,
    }
}
