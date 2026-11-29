use std::future::Future;

use platform_domain::Slug;
use uuid::Uuid;

use super::ExecutionError;

#[derive(Clone, Copy)]
pub struct PageSize(u16);

impl PageSize {
    pub fn new(limit: u16) -> Option<Self> {
        (1..=50).contains(&limit).then_some(Self(limit))
    }
    pub fn limit(self) -> usize {
        usize::from(self.0)
    }
    pub fn with_lookahead(self) -> i64 {
        i64::from(self.0) + 1
    }
}

pub struct DesiredState {
    pub version: i64,
    pub job_id: Uuid,
    pub owner: String,
    pub environment: String,
}

pub struct WorkloadExecution {
    pub intent_version: i64,
    pub state: String,
    pub message_id: Option<Uuid>,
    pub job_id: Option<Uuid>,
    pub desired_state: Option<DesiredState>,
}

pub struct JobDetails {
    pub job_id: Uuid,
    pub source_event_id: Uuid,
    pub stream_id: String,
    pub stream_version: i64,
    pub correlation_id: Uuid,
    pub command_id: Uuid,
    pub handler: &'static str,
    pub schema_version: i16,
    pub state: String,
    pub attempt_count: i64,
    pub max_attempts: i16,
    pub attempt_limit: i64,
    pub eligible_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub completed_at_ms: Option<i64>,
    pub lease_owner: Option<Uuid>,
    pub lease_expires_at_ms: Option<i64>,
    pub error_class: Option<String>,
    pub result: Option<JobResult>,
}

pub struct JobResult {
    pub disposition: String,
    pub owner: String,
    pub environment: String,
}

pub struct AttemptDetails {
    pub generation: i64,
    pub worker_id: Uuid,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub outcome: String,
    pub error_class: Option<String>,
}

pub trait ExecutionReader: Send + Sync {
    fn workload_execution(
        &self,
        name: &Slug,
    ) -> impl Future<Output = Result<Option<WorkloadExecution>, ExecutionError>> + Send;
    fn job(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<JobDetails>, ExecutionError>> + Send;
    fn workload_jobs(
        &self,
        name: &Slug,
        after: i64,
        size: PageSize,
    ) -> impl Future<Output = Result<Vec<JobDetails>, ExecutionError>> + Send;
    fn attempts(
        &self,
        id: Uuid,
        after: i64,
        size: PageSize,
    ) -> impl Future<Output = Result<Vec<AttemptDetails>, ExecutionError>> + Send;
    fn dead_letters(
        &self,
        after: Uuid,
        size: PageSize,
    ) -> impl Future<Output = Result<Vec<JobDetails>, ExecutionError>> + Send;
}
