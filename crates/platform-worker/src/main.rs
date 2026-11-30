use std::{
    error::Error,
    process::ExitCode,
    time::{Duration, Instant},
};

use platform_application::execution::{
    ClaimedJob, ExecutionHandler, ExecutionStore, LocalReconcile, reconcile,
};
use platform_infrastructure::{
    config::WorkerConfig,
    postgres::{Operation, OperationOutcome, Postgres},
    runtime::{ShutdownSignal, init_observability},
    telemetry::{SHUTDOWN_LIMIT, TRACE_TARGET, metrics::Metrics},
};
use tokio::{
    task::JoinSet,
    time::{MissedTickBehavior, interval, timeout},
};
use tracing::Instrument;
use uuid::Uuid;

#[tokio::main]
async fn main() -> ExitCode {
    let (telemetry, _) = match init_observability("platform-worker") {
        Ok(started) => started,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let result = run(telemetry.metrics()).await;
    telemetry.shutdown(SHUTDOWN_LIMIT).await;
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "worker exited");
            ExitCode::FAILURE
        }
    }
}

async fn run(metrics: &Metrics) -> Result<(), Box<dyn Error>> {
    let config = WorkerConfig::from_env()?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut shutdown = ShutdownSignal::register()?;
    let startup = async {
        let database = Postgres::connect(&config.database)
            .await
            .map_err(|_| "PostgreSQL connection failed")?
            .with_metrics(metrics);
        if !database.has_execution_schema().await.unwrap_or(false) {
            return Err(
                "compatible execution schema is unavailable; start the API to apply migrations",
            );
        }
        Ok(database)
    };
    let database = tokio::select! {
        biased;
        () = shutdown.received() => return Ok(()),
        result = startup => result?,
    };
    match args.as_slice() {
        [] => {
            metrics.observe_process("worker");
            metrics.initialize_worker();
            serve(database, &config, shutdown).await
        }
        [command] if command == "reconcile" => {
            let report = reconcile(&database, config.max_attempts, config.retry).await?;
            println!(
                "dispatched={} restored={} expired={} repaired={}",
                report.dispatched, report.restored, report.expired, report.repaired
            );
            database.close().await;
            Ok(())
        }
        [command, id] if command == "requeue" => {
            let id = id
                .to_str()
                .filter(|text| text.len() == 36)
                .and_then(|text| Uuid::try_parse(text).ok())
                .filter(|id| !id.is_nil())
                .ok_or("provide a hyphenated job UUID")?;
            let start = tokio::time::Instant::now();
            let requeued = database.requeue(id).await;
            let outcome = match &requeued {
                Ok(true) => OperationOutcome::Succeeded,
                Ok(false) => OperationOutcome::Rejected,
                Err(_) => OperationOutcome::Failed,
            };
            database
                .record_operation(Operation::JobRequeue, &[outcome], start)
                .await;
            if !requeued? {
                return Err("job is missing or is ineligible for requeue".into());
            }
            println!("requeued {id}");
            database.close().await;
            Ok(())
        }
        _ => Err("Usage: platform-worker [reconcile | requeue <job-id>]".into()),
    }
}

async fn serve(
    database: Postgres,
    config: &WorkerConfig,
    mut shutdown: ShutdownSignal,
) -> Result<(), Box<dyn Error>> {
    let mut jobs = JoinSet::new();
    tracing::info!(worker_id = %config.identity, concurrency = config.concurrency, "worker started");
    tokio::select! {
        biased;
        () = shutdown.received() => {},
        () = poll_jobs(&database, config, &mut jobs) => {},
    }
    tracing::info!(in_flight = jobs.len(), "worker shutdown requested");
    if timeout(config.shutdown_timeout, async {
        while let Some(done) = jobs.join_next().await {
            if done.is_err() {
                tracing::warn!("execution task ended unexpectedly");
            }
        }
        database.close().await;
    })
    .await
    .is_err()
    {
        jobs.abort_all();
        return Err("worker shutdown deadline exceeded; unfinished leases will expire".into());
    }
    tracing::info!("worker stopped");
    Ok(())
}

async fn poll_jobs(database: &Postgres, config: &WorkerConfig, jobs: &mut JoinSet<()>) {
    let mut poll = interval(config.poll_interval);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut storage_unavailable = false;
    loop {
        poll.tick().await;
        while let Some(done) = jobs.try_join_next() {
            if done.is_err() {
                tracing::warn!("execution task ended unexpectedly");
            }
        }
        let result = async {
            database.dispatch(config.max_attempts).await?;
            database.recover_expired(config.retry).await?;
            while jobs.len() < config.concurrency {
                let Some((job, origin)) =
                    database.claim_traced(config.identity, config.lease).await?
                else {
                    break;
                };
                let span = origin.attempt_span(&job);
                jobs.spawn(
                    process(database.clone(), job, config.lease, config.retry).instrument(span),
                );
            }
            Ok::<_, platform_application::execution::ExecutionError>(())
        }
        .await;
        database
            .metrics()
            .worker_poll(result.as_ref().err().map(|error| error.failure()));
        match (storage_unavailable, result) {
            (false, Err(error)) => {
                storage_unavailable = true;
                tracing::warn!(
                    failure = error.failure().as_str(),
                    "worker storage operation failed"
                );
            }
            (true, Ok(())) => {
                storage_unavailable = false;
                tracing::info!("worker storage recovered");
            }
            _ => {}
        }
    }
}

/// Keeps the in-flight count correct when an attempt returns early, panics or is aborted.
struct InFlight(Metrics);

impl InFlight {
    fn enter(metrics: &Metrics) -> Self {
        metrics.worker_in_flight(1);
        Self(metrics.clone())
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.worker_in_flight(-1);
    }
}

async fn process(
    database: Postgres,
    job: ClaimedJob,
    lease_for: Duration,
    retry: platform_application::execution::RetryPolicy,
) {
    let _in_flight = InFlight::enter(database.metrics());
    let start = Instant::now();
    let mut heartbeat = interval(lease_for / 3);
    heartbeat.tick().await;
    let effect = LocalReconcile
        .execute(&job)
        .instrument(tracing::info_span!(target: TRACE_TARGET, "execution.handle"));
    tokio::pin!(effect);
    let outcome = loop {
        tokio::select! {
            outcome = &mut effect => break outcome,
            _ = heartbeat.tick() => {
                if !matches!(database.renew(job.lease, lease_for).await, Ok(true)) {
                    tracing::warn!("could not renew execution lease");
                    return;
                }
            }
        }
    };
    let handled = outcome.is_ok();
    if let Err(failure) = outcome.as_ref() {
        tracing::info!(
            failure = failure.as_str(),
            "execution handler rejected intent"
        );
    }
    let settled = database
        .settle(job.lease, outcome, retry)
        .instrument(tracing::info_span!(target: TRACE_TARGET, "execution.settle"))
        .await;
    database
        .metrics()
        .attempt_duration(start.elapsed(), handled);
    match settled {
        Ok(true) => tracing::info!("execution attempt recorded"),
        Ok(false) => tracing::info!("execution lease no longer owned"),
        Err(error) => {
            let failure = error.failure();
            tracing::warn!(
                failure = failure.as_str(),
                "execution outcome could not be committed"
            );
            if handled && let Ok(true) = database.settle(job.lease, Err(failure), retry).await {
                tracing::info!(
                    failure = failure.as_str(),
                    "execution storage failure recorded"
                );
            }
        }
    }
}
