use std::{future::Future, time::Duration};

use platform_domain::{Environment, Manifest, Slug, execution::Failure};
use thiserror::Error;
use uuid::Uuid;

pub mod queries;

pub const RECONCILE_WORKLOAD: &str = "reconcile_workload";
pub const HANDLER_VERSION: i16 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lease {
    pub job_id: Uuid,
    pub worker_id: Uuid,
    pub generation: i64,
}

#[derive(Debug)]
pub struct ClaimedJob {
    pub lease: Lease,
    pub correlation_id: Uuid,
    pub intent: Result<Manifest, Failure>,
}

#[derive(Debug)]
pub struct DesiredSpec {
    pub owner: Slug,
    pub environment: Environment,
}

#[derive(Debug, Error)]
pub enum ExecutionError {
    #[error("execution storage failed")]
    Storage {
        class: Failure,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("execution bookkeeping invariant failed")]
    Invariant,
}

impl ExecutionError {
    pub fn failure(&self) -> Failure {
        match self {
            Self::Storage { class, .. } => *class,
            Self::Invariant => Failure::PermanentHandler,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    base: Duration,
    cap: Duration,
}

impl RetryPolicy {
    pub fn new(base: Duration, cap: Duration) -> Option<Self> {
        (base >= Duration::from_millis(1) && cap >= base && cap <= Duration::from_secs(3_600))
            .then_some(Self { base, cap })
    }

    pub fn delay_ms(self, job_id: Uuid, generation: i64) -> i64 {
        let exponent = generation.saturating_sub(1).clamp(0, 31) as u32;
        let cap = self.cap.as_millis() as u64;
        let delay = ((self.base.as_millis() as u64) << exponent).min(cap);
        let jitter = (job_id.as_u128() as u64 ^ generation as u64) % (delay / 4 + 1);
        (delay + jitter).min(cap) as i64
    }
}

pub trait ExecutionHandler: Send + Sync {
    fn execute(
        &self,
        job: &ClaimedJob,
    ) -> impl Future<Output = Result<DesiredSpec, Failure>> + Send;
}

pub struct LocalReconcile;

impl ExecutionHandler for LocalReconcile {
    async fn execute(&self, job: &ClaimedJob) -> Result<DesiredSpec, Failure> {
        let manifest = job.intent.as_ref().map_err(|failure| *failure)?;
        Ok(DesiredSpec {
            owner: manifest.workload.owner.clone(),
            environment: manifest.environment,
        })
    }
}

pub trait ExecutionStore: Send + Sync {
    fn dispatch(
        &self,
        max_attempts: i16,
    ) -> impl Future<Output = Result<u64, ExecutionError>> + Send;
    fn restore_missing_jobs(
        &self,
        max_attempts: i16,
    ) -> impl Future<Output = Result<u64, ExecutionError>> + Send;
    fn recover_expired(
        &self,
        policy: RetryPolicy,
    ) -> impl Future<Output = Result<u64, ExecutionError>> + Send;
    fn repair_desired_state(&self) -> impl Future<Output = Result<u64, ExecutionError>> + Send;
    fn claim(
        &self,
        worker: Uuid,
        lease_for: Duration,
    ) -> impl Future<Output = Result<Option<ClaimedJob>, ExecutionError>> + Send;
    fn renew(
        &self,
        lease: Lease,
        lease_for: Duration,
    ) -> impl Future<Output = Result<bool, ExecutionError>> + Send;
    fn settle(
        &self,
        lease: Lease,
        outcome: Result<DesiredSpec, Failure>,
        policy: RetryPolicy,
    ) -> impl Future<Output = Result<bool, ExecutionError>> + Send;
    fn requeue(&self, job: Uuid) -> impl Future<Output = Result<bool, ExecutionError>> + Send;
}

pub struct Reconciliation {
    pub dispatched: u64,
    pub restored: u64,
    pub expired: u64,
    pub repaired: u64,
}

pub async fn reconcile(
    store: &impl ExecutionStore,
    max_attempts: i16,
    policy: RetryPolicy,
) -> Result<Reconciliation, ExecutionError> {
    Ok(Reconciliation {
        dispatched: store.dispatch(max_attempts).await?,
        restored: store.restore_missing_jobs(max_attempts).await?,
        expired: store.recover_expired(policy).await?,
        repaired: store.repair_desired_state().await?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delay_grows_is_stable_and_respects_cap() {
        let policy =
            RetryPolicy::new(Duration::from_millis(100), Duration::from_millis(500)).unwrap();
        let job = Uuid::from_u128(99);
        let delays: Vec<_> = (1..=5).map(|n| policy.delay_ms(job, n)).collect();
        assert!((100..=125).contains(&delays[0]));
        assert!((200..=250).contains(&delays[1]));
        assert!((400..=500).contains(&delays[2]));
        assert_eq!(&delays[3..], &[500, 500]);
        assert_eq!(policy.delay_ms(job, 1), delays[0]);
        assert_eq!(policy.delay_ms(job, i64::MAX), 500);
        assert!(RetryPolicy::new(Duration::ZERO, Duration::from_secs(1)).is_none());
    }
}
