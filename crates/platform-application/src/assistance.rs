//! Advisory explanations of platform records. Nothing here can write, and no result is authoritative.

mod model;
mod redaction;
mod rules;

use std::future::Future;

use platform_domain::{Environment, Manifest, Slug};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::{
    execution::queries::{AttemptDetails, JobDetails, WorkloadExecution},
    governance::{Evaluation, GateDecision, OutcomeName},
    planning::Plan,
};
pub use model::Prompt;
pub use redaction::redact;

/// A manifest draft. `raw` holds unvalidated text when the document has the manifest's structure.
pub struct Draft {
    pub raw: Option<RawFields>,
    pub outcome: Result<Manifest, Issue>,
    /// The recorded intent of the same workload, if the caller may read it.
    pub current: Option<Manifest>,
}

pub struct RawFields {
    pub name: String,
    pub owner: String,
    pub environment: String,
}

/// An authoritative rejection, as the API reports it.
#[derive(Clone, Copy)]
pub struct Issue {
    pub code: &'static str,
    pub message: &'static str,
}

/// Everything a provider may see. The caller collects it with the actor's own permissions.
pub enum Facts {
    Manifest(Draft),
    Plan(Box<Plan>),
    Findings(Box<Evaluation>),
    Execution {
        workload: Slug,
        execution: WorkloadExecution,
        job: Option<Box<JobDetails>>,
        attempts: Vec<AttemptDetails>,
    },
}

impl Facts {
    /// The document for a model. It omits principals, tenants, subscriptions, worker identities and
    /// parameter bytes, and redacts every value that was not validated before.
    fn document(&self) -> Value {
        match self {
            Self::Manifest(draft) => json!({
                "draft": draft.raw.as_ref().map(|raw| json!({
                    "name": redact(&raw.name), "owner": redact(&raw.owner),
                    "environment": redact(&raw.environment),
                })),
                "accepted_by_validation": draft.outcome.is_ok(),
                "issue": draft.outcome.as_ref().err()
                    .map(|issue| json!({"code": issue.code, "message": issue.message})),
                "recorded": draft.current.as_ref().map(manifest_json),
                "environments": Environment::ALL.map(Environment::as_str),
            }),
            Self::Plan(plan) => json!({
                "workload": plan.content.workload, "owner": plan.content.owner,
                "workload_environment": plan.content.workload_environment,
                "landing_zone": plan.content.environment,
                "stream_version": plan.content.stream_version,
                "region": plan.content.region, "network": plan.content.network,
                "contract": plan.content.contract, "deployed": false,
            }),
            Self::Findings(evaluation) => json!({
                "workload": evaluation.workload, "decision": evaluation.decision,
                "policy": evaluation.policy_name, "policy_version": evaluation.policy_version,
                "findings": evaluation.findings.iter().map(|finding| json!({
                    "rule": finding.rule, "effect": finding.effect, "outcome": finding.outcome,
                    "resource_type": finding.resource_type, "explanation": finding.explanation,
                })).collect::<Vec<_>>(),
            }),
            Self::Execution {
                workload,
                execution,
                job,
                attempts,
            } => json!({
                "workload": workload.as_str(), "state": execution.state,
                "intent_version": execution.intent_version,
                "desired_version": execution.desired_state.as_ref().map(|state| state.version),
                "job": job.as_ref().map(|job| json!({
                    "state": job.state, "attempts": job.attempt_count,
                    "attempt_limit": job.attempt_limit, "error_class": job.error_class,
                })),
                "attempts": attempts.iter().map(|attempt| json!({
                    "generation": attempt.generation, "outcome": attempt.outcome,
                    "error_class": attempt.error_class,
                })).collect::<Vec<_>>(),
            }),
        }
    }

    /// The only workload a suggestion may name.
    fn suggestion_target(&self) -> Option<String> {
        match self {
            Self::Manifest(draft) => match &draft.outcome {
                Ok(manifest) => Some(manifest.workload.name.to_string()),
                Err(_) => draft.raw.as_ref().map(|raw| rules::slugify(&raw.name)),
            },
            _ => None,
        }
    }
}

fn manifest_json(manifest: &Manifest) -> Value {
    json!({
        "name": manifest.workload.name.as_str(), "owner": manifest.workload.owner.as_str(),
        "environment": manifest.environment.as_str(),
    })
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PointKind {
    Observation,
    Risk,
    Suggestion,
    NextStep,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub kind: PointKind,
    pub text: String,
}

/// Field values that passed the domain rules. Submitting them is a separate decision of the user.
#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
pub struct SuggestedManifest {
    pub name: String,
    pub owner: String,
    pub environment: &'static str,
}

#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
pub struct Advice {
    pub summary: String,
    pub points: Vec<Point>,
    pub suggested_manifest: Option<SuggestedManifest>,
}

/// Where the text came from. Deterministic rules are not model output and are never labeled as such.
#[derive(Clone, Copy, Debug, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    DeterministicRules,
    Model,
}

#[derive(Clone, Copy, Debug, Error, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ModelError {
    #[error("the model did not answer in time")]
    Timeout,
    #[error("the model could not be reached")]
    Unavailable,
    #[error("too many model requests are in progress")]
    Busy,
    #[error("the model answer failed validation")]
    InvalidAnswer,
}

#[derive(Debug, Serialize)]
pub struct Assistance {
    pub origin: Origin,
    /// Why the configured model was not used. The text then comes from deterministic rules.
    pub degraded: Option<ModelError>,
    pub authoritative: bool,
    pub advice: Advice,
}

/// A text completion without tools. Implementations bound time, size and concurrency.
pub trait TextModel: Send + Sync {
    fn complete(&self, prompt: &Prompt) -> impl Future<Output = Result<String, ModelError>> + Send;
}

/// The deterministic provider needs no model. With one, its answer is used only after validation.
pub struct Assistant<M> {
    model: Option<M>,
}

impl<M: TextModel> Assistant<M> {
    pub fn new(model: Option<M>) -> Self {
        Self { model }
    }

    pub fn has_model(&self) -> bool {
        self.model.is_some()
    }

    pub async fn advise(&self, facts: &Facts) -> Assistance {
        let degraded = match &self.model {
            None => None,
            Some(model) => match self.ask(model, facts).await {
                Ok(advice) => {
                    return Assistance {
                        origin: Origin::Model,
                        degraded: None,
                        authoritative: false,
                        advice,
                    };
                }
                Err(error) => Some(error),
            },
        };
        Assistance {
            origin: Origin::DeterministicRules,
            degraded,
            authoritative: false,
            advice: rules::advise(facts),
        }
    }

    async fn ask(&self, model: &M, facts: &Facts) -> Result<Advice, ModelError> {
        let answer = model.complete(&Prompt::new(facts)).await?;
        model::validate(&answer, facts)
    }
}

/// Blocking findings decide the summary, so both providers read them the same way.
fn blocking(evaluation: &Evaluation) -> usize {
    let blocked = evaluation.decision == GateDecision::Blocked;
    let blocks = evaluation.findings.iter().filter(|finding| {
        finding.blocks()
            && matches!(
                finding.outcome,
                OutcomeName::NonCompliant | OutcomeName::Indeterminate
            )
    });
    if blocked { blocks.count() } else { 0 }
}

#[cfg(test)]
mod tests;
