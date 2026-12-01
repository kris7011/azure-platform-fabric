//! The metric inventory. Every label value is a `&'static str` or comes from the router's own route
//! templates, so no caller-supplied text can become a label.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use opentelemetry::{
    KeyValue,
    metrics::{Counter, Gauge, Histogram, Meter, MeterProvider, UpDownCounter},
};
use platform_application::{CatalogError, CommandOutcome, planning::PlanError};
use platform_domain::execution::{Failure, JobState};

use super::SCOPE;
use crate::postgres::StateSample;

/// An eligible request is fast when it completes within this threshold, inclusive.
pub const LATENCY_THRESHOLD: Duration = Duration::from_millis(300);
/// Eligible work is timely when its first attempt begins within this threshold, inclusive.
pub const QUEUE_THRESHOLD: Duration = Duration::from_secs(5);

/// Its duration can depend on an optional model, so it is no service level indicator.
const ASSISTANCE_ROUTE: &str = "/v1/assistance";

const SECONDS: [f64; 13] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.2, 0.3, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0,
];
const QUEUE_SECONDS: [f64; 10] = [0.1, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 300.0, 900.0];

/// How one HTTP exchange ended. Only `Success` and `ServerError` are eligible for the SLIs, with one
/// exception for slow cancellations. See `sli`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HttpOutcome {
    Success,
    ClientError,
    Unauthenticated,
    /// The operator left an optional subsystem unconfigured. The response is 503 by contract.
    Disabled,
    ServerError,
    Cancelled,
}

impl HttpOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::ClientError => "client_error",
            Self::Unauthenticated => "unauthenticated",
            Self::Disabled => "disabled",
            Self::ServerError => "server_error",
            Self::Cancelled => "cancelled",
        }
    }

    /// Classifies a response status. A disabled subsystem cannot be told apart by status alone, so
    /// the caller passes that fact explicitly.
    pub fn classify(status: u16, disabled: bool) -> Self {
        match status {
            _ if disabled => Self::Disabled,
            401 => Self::Unauthenticated,
            400..=499 => Self::ClientError,
            500.. => Self::ServerError,
            _ => Self::Success,
        }
    }

    /// Returns whether the request was good, or `None` when it is not eligible. A caller that gave up
    /// after the latency threshold saw a failure, so a slow cancellation counts against the service.
    fn sli(self, elapsed: Duration) -> Option<bool> {
        match self {
            Self::Success => Some(true),
            Self::ServerError => Some(false),
            Self::Cancelled if elapsed > LATENCY_THRESHOLD => Some(false),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Readiness {
    Ready,
    Unavailable,
    Timeout,
}

impl Readiness {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Unavailable => "unavailable",
            Self::Timeout => "timeout",
        }
    }
}

/// What one attempt durably recorded. `Fenced` and `CommitFailed` changed nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttemptResult {
    Applied,
    Superseded,
    RetryScheduled,
    DeadLettered,
    Fenced,
    CommitFailed,
}

impl AttemptResult {
    const ALL: [Self; 6] = [
        Self::Applied,
        Self::Superseded,
        Self::RetryScheduled,
        Self::DeadLettered,
        Self::Fenced,
        Self::CommitFailed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Superseded => "superseded",
            Self::RetryScheduled => "retry_scheduled",
            Self::DeadLettered => "dead_lettered",
            Self::Fenced => "fenced",
            Self::CommitFailed => "commit_failed",
        }
    }

    pub(crate) fn of_state(state: JobState) -> Option<Self> {
        match state {
            JobState::RetryScheduled => Some(Self::RetryScheduled),
            JobState::DeadLettered => Some(Self::DeadLettered),
            _ => None,
        }
    }

    /// The outcome of the logical execution this attempt ended, if it ended one.
    fn terminal(self) -> Option<&'static str> {
        match self {
            Self::Applied | Self::Superseded => Some("succeeded"),
            Self::DeadLettered => Some("dead_lettered"),
            Self::RetryScheduled | Self::Fenced | Self::CommitFailed => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GovernanceOperation {
    PlanCreate,
    PolicyEvaluate,
    ExceptionRequest,
    ExceptionDecide,
    ApprovalIssue,
    ApprovalValidate,
}

impl GovernanceOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PlanCreate => "plan_create",
            Self::PolicyEvaluate => "policy_evaluate",
            Self::ExceptionRequest => "exception_request",
            Self::ExceptionDecide => "exception_decide",
            Self::ApprovalIssue => "approval_issue",
            Self::ApprovalValidate => "approval_validate",
        }
    }
}

fn plan_outcome(error: &PlanError) -> &'static str {
    match error {
        PlanError::Configuration | PlanError::Storage(_) => "failed",
        PlanError::InvalidRequest => "invalid",
        PlanError::Forbidden => "forbidden",
        PlanError::NotFound => "not_found",
        PlanError::SourceNotReady => "source_not_ready",
        PlanError::Stale => "stale",
        PlanError::Mismatch => "mismatch",
        PlanError::WrongOperation => "wrong_operation",
        PlanError::Expired => "expired",
        PlanError::Replayed => "replayed",
        PlanError::GovernanceDisabled => "disabled",
        PlanError::GovernanceRequired => "governance_required",
        PlanError::GovernanceBlocked => "blocked",
        PlanError::PolicyChanged => "policy_changed",
        PlanError::EvaluationExpired => "evaluation_expired",
        PlanError::NotExemptable => "not_exemptable",
        PlanError::ExceptionExists => "exception_exists",
        PlanError::ExceptionDecided => "exception_decided",
        PlanError::ExceptionInactive => "exception_inactive",
        PlanError::EvidenceIntegrity => "evidence_integrity",
    }
}

fn command_outcome(result: &Result<CommandOutcome, CatalogError>) -> &'static str {
    match result {
        Ok(outcome) if outcome.replayed => "replayed",
        Ok(_) => "accepted",
        Err(error) => command_error(error),
    }
}

fn command_error(error: &CatalogError) -> &'static str {
    match error {
        CatalogError::Storage(_) => "failed",
        CatalogError::Forbidden => "forbidden",
        CatalogError::Conflict => "conflict",
        CatalogError::StaleVersion => "stale_version",
        CatalogError::CommandIdConflict => "command_id_conflict",
        _ => "rejected",
    }
}

/// Collapses caller-chosen methods, which HTTP allows to be arbitrary tokens. Only spans carry the
/// method. As a metric label it would let callers multiply the number of series.
pub fn method_label(method: &str) -> &'static str {
    match method {
        "GET" => "GET",
        "HEAD" => "HEAD",
        "POST" => "POST",
        "PUT" => "PUT",
        _ => "other",
    }
}

/// The latest durable state sample. Values disappear when they become stale, so an old backlog is
/// never reported as the current one.
#[derive(Clone, Default)]
pub struct StateFeed(Arc<Mutex<Feed>>);

#[derive(Default)]
struct Feed {
    available: Option<bool>,
    sample: Option<(Instant, StateSample)>,
}

impl StateFeed {
    pub fn publish(&self, sample: Option<StateSample>) {
        let mut feed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        feed.available = Some(sample.is_some());
        if let Some(sample) = sample {
            feed.sample = Some((Instant::now(), sample));
        }
    }

    fn available(&self) -> Option<bool> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .available
    }

    fn fresh<T>(&self, max_age: Duration, read: impl Fn(&StateSample) -> T) -> Option<T> {
        let feed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (at, sample) = feed.sample.as_ref()?;
        (at.elapsed() <= max_age).then(|| read(sample))
    }
}

struct Instruments {
    meter: Meter,
    http_duration: Histogram<f64>,
    http_active: UpDownCounter<i64>,
    sli_requests: Counter<u64>,
    readiness: Counter<u64>,
    commands: Counter<u64>,
    events: Counter<u64>,
    db_duration: Histogram<f64>,
    dispatched: Counter<u64>,
    attempts: Counter<u64>,
    attempt_duration: Histogram<f64>,
    completed: Counter<u64>,
    queue_wait: Histogram<f64>,
    sli_starts: Counter<u64>,
    renewals: Counter<u64>,
    recoveries: Counter<u64>,
    worker_storage: Gauge<u64>,
    worker_polls: Counter<u64>,
    worker_in_flight: UpDownCounter<i64>,
    governance: Counter<u64>,
    governance_duration: Histogram<f64>,
    decisions: Counter<u64>,
    transitions: Counter<u64>,
    evidence_failures: Counter<u64>,
}

#[derive(Clone)]
pub struct Metrics(Arc<Instruments>);

impl Metrics {
    pub fn new(provider: &dyn MeterProvider) -> Self {
        let meter = provider.meter(SCOPE);
        let counter = |name: &'static str, description: &'static str| {
            meter
                .u64_counter(name)
                .with_description(description)
                .build()
        };
        let histogram = |name: &'static str, description: &'static str, bounds: &[f64]| {
            meter
                .f64_histogram(name)
                .with_unit("s")
                .with_description(description)
                .with_boundaries(bounds.to_vec())
                .build()
        };
        Self(Arc::new(Instruments {
            http_duration: histogram(
                "http.server.request.duration",
                "Server-side duration of HTTP exchanges by route template and outcome.",
                &SECONDS,
            ),
            http_active: meter
                .i64_up_down_counter("http.server.active_requests")
                .with_description("HTTP requests in progress.")
                .build(),
            sli_requests: counter(
                "fabric.api.sli.requests",
                "Requests eligible for the API indicators.",
            ),
            readiness: counter(
                "fabric.api.readiness.checks",
                "Readiness checks by dependency result.",
            ),
            commands: counter(
                "fabric.commands",
                "Workload commands by their returned outcome.",
            ),
            events: counter(
                "fabric.events.appended",
                "Events whose append transaction committed.",
            ),
            db_duration: histogram(
                "fabric.db.operation.duration",
                "Duration of named storage operations, including connection acquisition.",
                &SECONDS,
            ),
            dispatched: counter(
                "fabric.execution.dispatched",
                "Outbox messages marked dispatched.",
            ),
            attempts: counter(
                "fabric.execution.attempts",
                "Execution attempts by durable result.",
            ),
            attempt_duration: histogram(
                "fabric.execution.attempt.duration",
                "Time from claim to recorded attempt result.",
                &SECONDS,
            ),
            completed: counter(
                "fabric.execution.completed",
                "Logical executions that reached a terminal state.",
            ),
            queue_wait: histogram(
                "fabric.execution.queue.wait",
                "Time from recorded intent to the first attempt.",
                &QUEUE_SECONDS,
            ),
            sli_starts: counter(
                "fabric.execution.sli.starts",
                "First attempts by queue timeliness.",
            ),
            renewals: counter(
                "fabric.execution.lease.renewals",
                "Lease renewals by outcome.",
            ),
            recoveries: counter(
                "fabric.execution.lease.recoveries",
                "Expired leases recovered.",
            ),
            worker_storage: meter
                .u64_gauge("fabric.worker.storage.available")
                .with_description("1 when the latest worker poll reached storage, otherwise 0.")
                .build(),
            worker_polls: counter("fabric.worker.polls", "Worker poll cycles by outcome."),
            worker_in_flight: meter
                .i64_up_down_counter("fabric.worker.in_flight")
                .with_description("Execution attempts in progress in this worker.")
                .build(),
            governance: counter(
                "fabric.governance.operations",
                "Planning and governance operations by outcome.",
            ),
            governance_duration: histogram(
                "fabric.governance.operation.duration",
                "Duration of planning and governance operations.",
                &SECONDS,
            ),
            decisions: counter(
                "fabric.governance.decisions",
                "Committed policy evaluations by decision.",
            ),
            transitions: counter(
                "fabric.governance.exception.transitions",
                "Committed policy exception transitions.",
            ),
            evidence_failures: counter(
                "fabric.evidence.failures",
                "Evidence that could not be recorded or verified.",
            ),
            meter,
        }))
    }

    /// Records nothing. The default for tests and for processes without telemetry.
    pub fn disabled() -> Self {
        Self::new(&opentelemetry::metrics::noop::NoopMeterProvider::new())
    }

    /// Starts API counters at zero, so the first event is an increase and absence means no telemetry.
    pub fn initialize_api(&self) {
        let metrics = &self.0;
        for (result, latency) in [("good", "within"), ("good", "beyond"), ("bad", "any")] {
            self.count_sli(0, result, latency);
        }
        for outcome in [Readiness::Ready, Readiness::Unavailable, Readiness::Timeout] {
            metrics.readiness.add(0, &[outcome_label(outcome.as_str())]);
        }
        for reason in ["conflict", "integrity", "storage"] {
            metrics
                .evidence_failures
                .add(0, &[KeyValue::new("reason", reason)]);
        }
    }

    pub fn initialize_worker(&self) {
        let metrics = &self.0;
        for result in AttemptResult::ALL {
            metrics.attempts.add(0, &[outcome_label(result.as_str())]);
        }
        for outcome in ["succeeded", "dead_lettered"] {
            metrics.completed.add(0, &[outcome_label(outcome)]);
        }
        for outcome in ["retry_scheduled", "dead_lettered"] {
            metrics.recoveries.add(0, &[outcome_label(outcome)]);
        }
        for outcome in ["renewed", "lost", "failed"] {
            metrics.renewals.add(0, &[outcome_label(outcome)]);
        }
        for outcome in ["ok", "failed"] {
            metrics.worker_polls.add(0, &[outcome_label(outcome)]);
        }
        for timeliness in ["within", "beyond"] {
            metrics
                .sli_starts
                .add(0, &[KeyValue::new("timeliness", timeliness)]);
        }
        metrics.dispatched.add(0, &[]);
    }

    /// Follows one exchange. Dropping the guard before `finish` records a cancellation or a panic.
    pub fn begin_request(&self, route: &str) -> RequestGuard {
        self.0.http_active.add(1, &[]);
        RequestGuard {
            metrics: self.clone(),
            route: route.to_owned(),
            // Assistance is advisory and may wait for a model that is not part of the platform.
            eligible: route.starts_with("/v1/") && route != ASSISTANCE_ROUTE,
            start: Instant::now(),
            finished: false,
        }
    }

    fn count_sli(&self, count: u64, result: &'static str, latency: &'static str) {
        self.0.sli_requests.add(
            count,
            &[
                KeyValue::new("result", result),
                KeyValue::new("latency", latency),
            ],
        );
    }

    fn request(&self, route: &str, eligible: bool, outcome: HttpOutcome, elapsed: Duration) {
        self.0.http_active.add(-1, &[]);
        self.0.http_duration.record(
            elapsed.as_secs_f64(),
            &[
                KeyValue::new("http.route", route.to_owned()),
                outcome_label(outcome.as_str()),
            ],
        );
        match outcome.sli(elapsed).filter(|_| eligible) {
            Some(true) if elapsed <= LATENCY_THRESHOLD => self.count_sli(1, "good", "within"),
            Some(true) => self.count_sli(1, "good", "beyond"),
            Some(false) => self.count_sli(1, "bad", "any"),
            None => {}
        }
    }

    pub fn readiness(&self, outcome: Readiness) {
        self.0.readiness.add(1, &[outcome_label(outcome.as_str())]);
    }

    pub fn command(&self, command: &'static str, result: &Result<CommandOutcome, CatalogError>) {
        self.count_command(command, command_outcome(result));
    }

    pub fn registration<T>(&self, result: &Result<T, CatalogError>) {
        let outcome = match result {
            Ok(_) => "accepted",
            Err(error) => command_error(error),
        };
        self.count_command("register", outcome);
    }

    fn count_command(&self, command: &'static str, outcome: &'static str) {
        self.0.commands.add(
            1,
            &[KeyValue::new("command", command), outcome_label(outcome)],
        );
    }

    pub(crate) fn event_appended(&self, event_type: &'static str) {
        self.0
            .events
            .add(1, &[KeyValue::new("event_type", event_type)]);
    }

    pub(crate) fn storage(&self, operation: &'static str, start: Instant, succeeded: bool) {
        self.0.db_duration.record(
            start.elapsed().as_secs_f64(),
            &[
                KeyValue::new("operation", operation),
                outcome_label(if succeeded { "ok" } else { "error" }),
            ],
        );
    }

    pub(crate) fn dispatched(&self, count: u64) {
        self.0.dispatched.add(count, &[]);
    }

    /// Call this only after the attempt's transaction has committed, been refused or failed.
    pub(crate) fn attempt(&self, result: AttemptResult) {
        let metrics = &self.0;
        metrics.attempts.add(1, &[outcome_label(result.as_str())]);
        if let Some(outcome) = result.terminal() {
            metrics.completed.add(1, &[outcome_label(outcome)]);
        }
    }

    pub fn attempt_duration(&self, elapsed: Duration, handled: bool) {
        let handler = if handled { "accepted" } else { "rejected" };
        self.0
            .attempt_duration
            .record(elapsed.as_secs_f64(), &[KeyValue::new("handler", handler)]);
    }

    /// Counts a logical execution once, when its first attempt begins.
    pub(crate) fn first_start(&self, wait: Duration) {
        self.0.queue_wait.record(wait.as_secs_f64(), &[]);
        let timeliness = if wait <= QUEUE_THRESHOLD {
            "within"
        } else {
            "beyond"
        };
        self.0
            .sli_starts
            .add(1, &[KeyValue::new("timeliness", timeliness)]);
    }

    pub(crate) fn renewal(&self, outcome: &'static str) {
        self.0.renewals.add(1, &[outcome_label(outcome)]);
    }

    /// An expired lease ended an attempt that its worker never settled.
    pub(crate) fn recovered(&self, state: JobState) {
        self.0.recoveries.add(1, &[outcome_label(state.as_str())]);
        if let Some(result) = AttemptResult::of_state(state) {
            self.attempt(result);
        }
    }

    pub fn worker_poll(&self, failure: Option<Failure>) {
        let available = failure.is_none();
        self.0.worker_storage.record(u64::from(available), &[]);
        let outcome = if available { "ok" } else { "failed" };
        self.0.worker_polls.add(1, &[outcome_label(outcome)]);
    }

    pub fn worker_in_flight(&self, change: i64) {
        self.0.worker_in_flight.add(change, &[]);
    }

    pub fn governance<T>(
        &self,
        operation: GovernanceOperation,
        start: Instant,
        result: &Result<T, PlanError>,
    ) {
        let operation = KeyValue::new("operation", operation.as_str());
        let outcome = result.as_ref().map_or_else(plan_outcome, |_| "succeeded");
        self.0.governance_duration.record(
            start.elapsed().as_secs_f64(),
            std::slice::from_ref(&operation),
        );
        self.0
            .governance
            .add(1, &[operation, outcome_label(outcome)]);
    }

    pub fn decision(&self, allowed: bool) {
        let decision = if allowed { "allowed" } else { "blocked" };
        self.0
            .decisions
            .add(1, &[KeyValue::new("decision", decision)]);
    }

    pub fn exception_transition(&self, transition: &'static str) {
        self.0
            .transitions
            .add(1, &[KeyValue::new("transition", transition)]);
    }

    pub(crate) fn evidence_failure(&self, reason: &'static str) {
        self.0
            .evidence_failures
            .add(1, &[KeyValue::new("reason", reason)]);
    }

    /// Reports that this process is exporting. Its absence means missing telemetry, not health.
    pub fn observe_process(&self, role: &'static str) {
        let _ = self
            .0
            .meter
            .u64_observable_gauge("fabric.process.up")
            .with_description("1 while this process exports telemetry.")
            .with_callback(move |observer| observer.observe(1, &[KeyValue::new("role", role)]))
            .build();
    }

    pub(crate) fn observe_pool(&self, pool: sqlx::PgPool) {
        let _ = self
            .0
            .meter
            .u64_observable_gauge("fabric.db.pool.connections")
            .with_description("Connections of this process by state, and their configured limit.")
            .with_callback(move |observer| {
                let (size, idle) = (u64::from(pool.size()), pool.num_idle() as u64);
                let limit = u64::from(pool.options().get_max_connections());
                for (state, value) in [
                    ("idle", idle),
                    ("used", size.saturating_sub(idle)),
                    ("limit", limit),
                ] {
                    observer.observe(value, &[KeyValue::new("state", state)]);
                }
            })
            .build();
    }

    /// Exports durable state that every replica would report identically. Only the API samples it,
    /// and the recording rules take the maximum across API replicas.
    pub fn observe_state(&self, feed: &StateFeed, max_age: Duration) {
        let meter = &self.0.meter;
        let source = feed.clone();
        let _ = meter
            .u64_observable_gauge("fabric.database.available")
            .with_description("1 when the latest state sample succeeded, otherwise 0.")
            .with_callback(move |observer| {
                if let Some(available) = source.available() {
                    observer.observe(u64::from(available), &[]);
                }
            })
            .build();
        let source = feed.clone();
        let _ = meter
            .i64_observable_gauge("fabric.execution.outbox.pending")
            .with_description("Undispatched outbox messages, capped at the sampling limit.")
            .with_callback(move |observer| {
                if let Some(value) = source.fresh(max_age, |sample| sample.outbox_pending) {
                    observer.observe(value, &[]);
                }
            })
            .build();
        let source = feed.clone();
        let _ = meter
            .i64_observable_gauge("fabric.execution.jobs")
            .with_description("Durable jobs by unfinished or failed state, capped at the limit.")
            .with_callback(move |observer| {
                for (state, value) in source
                    .fresh(max_age, |sample| sample.jobs)
                    .into_iter()
                    .flatten()
                {
                    observer.observe(value, &[KeyValue::new("state", state)]);
                }
            })
            .build();
        let source = feed.clone();
        let _ = meter
            .f64_observable_gauge("fabric.execution.oldest.age")
            .with_unit("s")
            .with_description("Age of the oldest waiting work. Zero when nothing is waiting.")
            .with_callback(move |observer| {
                for (queue, value) in source
                    .fresh(max_age, |sample| sample.oldest_age)
                    .into_iter()
                    .flatten()
                {
                    observer.observe(value, &[KeyValue::new("queue", queue)]);
                }
            })
            .build();
        let source = feed.clone();
        let _ = meter
            .i64_observable_gauge("fabric.projection.discrepancies")
            .with_description("Streams whose projection differs from the durable event head.")
            .with_callback(move |observer| {
                for (kind, value) in source
                    .fresh(max_age, |sample| sample.discrepancies)
                    .flatten()
                    .into_iter()
                    .flatten()
                {
                    observer.observe(value, &[KeyValue::new("kind", kind)]);
                }
            })
            .build();
        let source = feed.clone();
        let _ = meter
            .u64_observable_counter("fabric.operations")
            .with_description("Administrative operations recorded durably, by outcome.")
            .with_callback(move |observer| {
                for total in source
                    .fresh(max_age, |sample| sample.operations.clone())
                    .into_iter()
                    .flatten()
                {
                    let labels = [
                        KeyValue::new("operation", total.operation),
                        outcome_label(total.outcome),
                    ];
                    observer.observe(total.total, &labels);
                }
            })
            .build();
        let source = feed.clone();
        let _ = meter
            .f64_observable_gauge("fabric.operations.last.duration")
            .with_unit("s")
            .with_description("Duration of the latest administrative operation, by outcome.")
            .with_callback(move |observer| {
                for total in source
                    .fresh(max_age, |sample| sample.operations.clone())
                    .into_iter()
                    .flatten()
                {
                    let labels = [
                        KeyValue::new("operation", total.operation),
                        outcome_label(total.outcome),
                    ];
                    if let Some(duration) = total.last_duration {
                        observer.observe(duration.as_secs_f64(), &labels);
                    }
                }
            })
            .build();
    }
}

fn outcome_label(outcome: &'static str) -> KeyValue {
    KeyValue::new("outcome", outcome)
}

pub struct RequestGuard {
    metrics: Metrics,
    route: String,
    eligible: bool,
    start: Instant,
    finished: bool,
}

impl RequestGuard {
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    pub fn finish(mut self, outcome: HttpOutcome) {
        self.record(outcome);
    }

    fn record(&mut self, outcome: HttpOutcome) {
        if !std::mem::replace(&mut self.finished, true) {
            let elapsed = self.start.elapsed();
            self.metrics
                .request(&self.route, self.eligible, outcome, elapsed);
        }
    }
}

impl Drop for RequestGuard {
    fn drop(&mut self) {
        self.record(if std::thread::panicking() {
            HttpOutcome::ServerError
        } else {
            HttpOutcome::Cancelled
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_responses_without_confusing_rejections_with_failures() {
        use HttpOutcome::*;
        for (status, disabled, expected) in [
            (200, false, Success),
            (201, false, Success),
            (304, false, Success),
            (400, false, ClientError),
            (401, false, Unauthenticated),
            (403, false, ClientError),
            (409, false, ClientError),
            (499, false, ClientError),
            (500, false, ServerError),
            (503, false, ServerError),
            (503, true, Disabled),
        ] {
            assert_eq!(
                HttpOutcome::classify(status, disabled),
                expected,
                "{status}"
            );
        }
    }

    #[test]
    fn eligibility_excludes_client_outcomes_but_not_slow_cancellations() {
        let boundary = LATENCY_THRESHOLD;
        let slow = boundary + Duration::from_nanos(1);
        assert_eq!(HttpOutcome::Success.sli(slow), Some(true));
        assert_eq!(HttpOutcome::ServerError.sli(Duration::ZERO), Some(false));
        assert_eq!(HttpOutcome::Cancelled.sli(boundary), None);
        assert_eq!(HttpOutcome::Cancelled.sli(slow), Some(false));
        for outcome in [
            HttpOutcome::ClientError,
            HttpOutcome::Unauthenticated,
            HttpOutcome::Disabled,
        ] {
            assert_eq!(outcome.sli(slow), None);
        }
    }

    #[test]
    fn only_settled_attempts_end_a_logical_execution() {
        let terminal: Vec<_> = AttemptResult::ALL
            .into_iter()
            .map(AttemptResult::terminal)
            .collect();
        assert_eq!(
            terminal,
            [
                Some("succeeded"),
                Some("succeeded"),
                None,
                Some("dead_lettered"),
                None,
                None
            ]
        );
    }

    #[test]
    fn unknown_methods_share_one_label() {
        assert_eq!(method_label("PUT"), "PUT");
        for method in ["put", "X-CUSTOM-1", "DELETE", ""] {
            assert_eq!(method_label(method), "other");
        }
    }

    #[test]
    fn stale_state_is_withheld_while_availability_is_still_reported() {
        let feed = StateFeed::default();
        assert_eq!(feed.available(), None);
        feed.publish(Some(StateSample::default()));
        assert_eq!(feed.available(), Some(true));
        assert_eq!(
            feed.fresh(Duration::from_secs(60), |sample| sample.outbox_pending),
            Some(0)
        );
        feed.publish(None);
        assert_eq!(feed.available(), Some(false));
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(
            feed.fresh(Duration::ZERO, |sample| sample.outbox_pending),
            None
        );
    }
}
