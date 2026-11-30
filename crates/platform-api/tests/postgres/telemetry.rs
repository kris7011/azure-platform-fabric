//! Telemetry claims that depend on committed database state.

use std::time::Instant;

use opentelemetry::trace::SpanKind;
use platform_application::{
    execution::{ExecutionHandler, ExecutionStore, LocalReconcile},
    governance::Governor,
    planning::{Planner, Targets},
};
use platform_domain::execution::Failure;
use platform_infrastructure::{
    config::{TelemetryConfig, TelemetryMode},
    postgres::{Operation, OperationOutcome, ProjectionSweep, SWEEP_STREAMS},
    telemetry::{
        Telemetry,
        metrics::{QUEUE_THRESHOLD, StateFeed},
        trace::Origin,
    },
};
use tracing::{Instrument, instrument::WithSubscriber, subscriber::NoSubscriber};

use super::{
    execution::{lease, retry, scalar, seed, sql},
    governance::{self, TEMPLATE, governed},
    identity::*,
    probe::{Probe, assert_in_inventory, attribute, finished, named, record_spans, spans_of},
    *,
};

const ATTEMPTS: &str = "fabric.execution.attempts";
const COMPLETED: &str = "fabric.execution.completed";

fn measured(pool: &PgPool, probe: &Probe) -> Postgres {
    Postgres::new(pool.clone()).with_metrics(&probe.metrics)
}

fn new_trace() -> String {
    Uuid::new_v4().simple().to_string()
}

async fn submit_in_trace(router: &Router, trace: &str) -> StatusCode {
    let mut request = manifest_request(Method::POST, "ledger", "ledger-team", Uuid::new_v4(), None);
    let header = format!("00-{trace}-00f067aa0ba902b7-01");
    request
        .headers_mut()
        .insert("traceparent", header.parse().unwrap());
    send(router, request).await.0
}

async fn stored_trace(pool: &PgPool) -> Option<String> {
    scalar(pool, "SELECT traceparent FROM execution_outbox").await
}

async fn expire(pool: &PgPool) {
    sql(
        pool,
        "UPDATE execution_jobs SET lease_expires_at = clock_timestamp() - interval '1 second'
         WHERE state = 'running'",
    )
    .await;
}

async fn make_due(pool: &PgPool) {
    sql(
        pool,
        "UPDATE execution_jobs SET eligible_at = clock_timestamp()",
    )
    .await;
}

/// Runs one attempt the way the worker does, and returns whether it was recorded.
async fn attempt(database: &Postgres, outcome: Option<Failure>) -> (Uuid, bool) {
    let worker = Uuid::new_v4();
    let (job, origin) = database
        .claim_traced(worker, lease())
        .await
        .unwrap()
        .unwrap();
    let span = origin.attempt_span(&job);
    let effect = match outcome {
        Some(failure) => Err(failure),
        None => LocalReconcile.execute(&job).await,
    };
    let recorded = database
        .settle(job.lease, effect, retry())
        .instrument(span)
        .await
        .unwrap();
    (worker, recorded)
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn one_trace_links_the_request_the_outbox_and_an_attempt_after_a_restart(pool: PgPool) {
    record_spans();
    let probe = Probe::new();
    let trace = new_trace();
    let app = platform_api::app(measured(&pool, &probe), Duration::from_secs(1));
    assert_eq!(submit_in_trace(&app, &trace).await, StatusCode::CREATED);

    let spans = spans_of(&trace);
    let mut parent = named(&spans, "POST /v1/workload-manifests");
    for name in ["command.execute", "event.persist", "outbox.enqueue"] {
        let child = named(&spans, name);
        assert_eq!(
            child.parent_span_id,
            parent.span_context.span_id(),
            "{name}"
        );
        parent = child;
    }
    let persist = named(&spans, "event.persist").span_context.span_id();
    for name in ["projection.update", "transaction.commit"] {
        assert_eq!(named(&spans, name).parent_span_id, persist, "{name}");
    }
    // Only the producer position is stored, next to the event and not inside it.
    let enqueue = named(&spans, "outbox.enqueue");
    assert_eq!(enqueue.span_kind, SpanKind::Producer);
    let expected = format!("00-{trace}-{}-01", enqueue.span_context.span_id());
    assert_eq!(stored_trace(&pool).await, Some(expected));
    let payload: Value = scalar(&pool, "SELECT payload FROM workload_events").await;
    assert_eq!(
        payload,
        json!({"owner": "ledger-team", "environment": "staging"})
    );

    // A first worker dies while it holds the lease. Nothing about the trace survives in memory.
    let first = Postgres::new(pool.clone());
    assert_eq!(first.dispatch(2).await.unwrap(), 1);
    let (lost, origin) = first
        .claim_traced(Uuid::new_v4(), lease())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(origin, Origin::Continued(_)));
    drop(origin.attempt_span(&lost));
    expire(&pool).await;
    let second = measured(&pool, &probe);
    assert_eq!(second.recover_expired(retry()).await.unwrap(), 1);
    make_due(&pool).await;
    let (worker, recorded) = attempt(&second, None).await;
    assert!(recorded);

    let enqueue = enqueue.span_context.span_id();
    let spans = spans_of(&trace);
    let attempts: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "execution.attempt")
        .collect();
    assert_eq!(attempts.len(), 2);
    for span in &attempts {
        // Both are children of the producer. The retry is not a child of the lost attempt.
        assert_eq!(span.parent_span_id, enqueue);
        assert_eq!(span.span_kind, SpanKind::Consumer);
        assert_eq!(
            attribute(span, "job_id"),
            Some(lost.lease.job_id.to_string())
        );
    }
    let generations: Vec<_> = attempts
        .iter()
        .map(|span| attribute(span, "generation"))
        .collect();
    assert_eq!(generations, [Some("1".into()), Some("2".into())]);
    assert_eq!(
        attribute(attempts[1], "worker_id"),
        Some(worker.to_string())
    );
    assert_eq!(
        attribute(attempts[1], "fabric.attempt.result"),
        Some("applied".into())
    );

    // One dispatch batch can serve many requests, so it links to them from a trace of its own.
    let dispatched = finished(|span| {
        span.name == "execution.dispatch"
            && span
                .links
                .iter()
                .any(|link| link.span_context.span_id() == enqueue)
    });
    assert_eq!(dispatched.len(), 1);
    assert_ne!(dispatched[0].span_context.trace_id().to_string(), trace);
    assert_eq!(
        dispatched[0].parent_span_id,
        opentelemetry::trace::SpanId::INVALID
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn retries_continue_the_trace_and_operator_requeues_only_link_to_it(pool: PgPool) {
    record_spans();
    let probe = Probe::new();
    let database = measured(&pool, &probe);
    let trace = new_trace();
    let app = platform_api::app(database.clone(), Duration::from_secs(1));
    assert_eq!(submit_in_trace(&app, &trace).await, StatusCode::CREATED);
    database.dispatch(2).await.unwrap();
    attempt(&database, Some(Failure::TransientStorage)).await;
    make_due(&pool).await;
    attempt(&database, Some(Failure::TransientStorage)).await;
    let job: Uuid = scalar(&pool, "SELECT job_id FROM execution_jobs").await;
    assert!(database.requeue(job).await.unwrap());
    attempt(&database, None).await;

    let in_trace = spans_of(&trace);
    let within = in_trace
        .iter()
        .filter(|span| span.name == "execution.attempt");
    let results: Vec<_> = within
        .map(|span| attribute(span, "fabric.attempt.result").unwrap())
        .collect();
    assert_eq!(results, ["retry_scheduled", "dead_lettered"]);
    let requeued = finished(|span| {
        span.name == "execution.attempt"
            && attribute(span, "job_id") == Some(job.to_string())
            && span.span_context.trace_id().to_string() != trace
    });
    assert_eq!(requeued.len(), 1);
    assert_eq!(requeued[0].links.len(), 1);
    let enqueue = named(&in_trace, "outbox.enqueue").span_context.span_id();
    assert_eq!(requeued[0].links[0].span_context.span_id(), enqueue);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires disposable PostgreSQL"]
async fn the_upgrade_preserves_jobs_that_have_no_trace_context(pool: PgPool) {
    MIGRATOR.run_to(6, &pool).await.unwrap();
    let historic = identity();
    let (event, job) = (Uuid::new_v4(), Uuid::new_v4());
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO workload_command_receipts VALUES ($1, $2, $3)")
        .bind(historic.command_id)
        .bind(json!({"request_version":1,"intent":"submit","expected_version":0,"name":"ledger","owner":"ledger-team","environment":"development"}))
        .bind(event).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO workload_events (event_id, stream_id, stream_version, event_type, event_schema_version, command_id, correlation_id, payload) VALUES ($1, 'ledger', 1, 'WorkloadManifestSubmitted', 1, $2, $3, $4)")
        .bind(event).bind(historic.command_id).bind(historic.correlation_id)
        .bind(json!({"owner":"ledger-team","environment":"development"})).execute(&mut *tx).await.unwrap();
    sqlx::query(
        "INSERT INTO workload_projection VALUES ('ledger', 'ledger-team', 'development', 1)",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("INSERT INTO execution_outbox (message_id, source_event_id, message_type, schema_version) VALUES ($1, $2, 'reconcile_workload', 1)")
        .bind(job).bind(event).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let history = |pool: PgPool| async move {
        scalar::<Value>(
            &pool,
            "SELECT jsonb_build_array(to_jsonb(e), to_jsonb(r)) FROM workload_events e JOIN workload_command_receipts r USING (event_id)",
        )
        .await
    };
    let before = history(pool.clone()).await;

    record_spans();
    let probe = Probe::new();
    let database = measured(&pool, &probe);
    assert!(!database.has_execution_schema().await.unwrap());
    database.migrate().await.unwrap();
    assert!(database.has_execution_schema().await.unwrap());
    assert_eq!(history(pool.clone()).await, before);
    assert_eq!(stored_trace(&pool).await, None);
    let message: String = scalar(&pool, "SELECT message_type FROM execution_outbox").await;
    assert_eq!(
        message,
        platform_application::execution::RECONCILE_WORKLOAD,
        "the fixture uses the real message type"
    );
    database.dispatch(4).await.unwrap();
    let (claimed, origin) = database
        .claim_traced(Uuid::new_v4(), lease())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(origin, Origin::Unknown);
    let effect = LocalReconcile.execute(&claimed).await;
    let span = origin.attempt_span(&claimed);
    let recorded = database
        .settle(claimed.lease, effect, retry())
        .instrument(span);
    assert!(recorded.await.unwrap());
    let spans = finished(|span| attribute(span, "job_id") == Some(job.to_string()));
    let root = named(&spans, "execution.attempt");
    assert_eq!(root.parent_span_id, opentelemetry::trace::SpanId::INVALID);
    assert!(root.links.is_empty());
    assert_eq!(probe.value(ATTEMPTS, &[("outcome", "applied")]), Some(1.0));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn the_database_accepts_only_normalized_trace_positions(pool: PgPool) {
    // Without a tracing layer, nothing is stored.
    seed(&Postgres::new(pool.clone()))
        .with_subscriber(NoSubscriber::default())
        .await;
    assert_eq!(stored_trace(&pool).await, None);
    let valid = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
    let update = |value: String| {
        sqlx::query("UPDATE execution_outbox SET traceparent = $1")
            .bind(value)
            .execute(&pool)
    };
    update(valid.into()).await.unwrap();
    update(valid.replace("-01", "-00")).await.unwrap();
    for invalid in [
        "".to_owned(),
        valid.to_uppercase(),
        valid.replace("-01", "-02"),
        valid.replace("00-", "01-"),
        format!("{valid}-extra"),
        format!("{valid}\n"),
        valid.replace("0af7651916cd43dd8448eb211c80319c", &"0".repeat(32)),
        valid.replace("b7ad6b7169203331", &"0".repeat(16)),
    ] {
        assert!(update(invalid.clone()).await.is_err(), "{invalid}");
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn only_committed_commands_and_events_are_counted(pool: PgPool) {
    let probe = Probe::new();
    let app = platform_api::app(measured(&pool, &probe), Duration::from_secs(1));
    let command = Uuid::new_v4();
    let submit = || manifest_request(Method::POST, "ledger", "ledger-team", command, None);
    sql(
        &pool,
        "ALTER TABLE execution_outbox ADD CONSTRAINT reject_fixture CHECK (false)",
    )
    .await;
    assert_eq!(
        send(&app, submit()).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let events = "fabric.events.appended";
    let append = |outcome| [("operation", "event_append"), ("outcome", outcome)];
    assert_eq!(probe.value(events, &[]), None);
    let storage = "fabric.db.operation.duration";
    assert_eq!(probe.value(storage, &append("error")), Some(1.0));
    sql(
        &pool,
        "ALTER TABLE execution_outbox DROP CONSTRAINT reject_fixture",
    )
    .await;

    // A constraint that is checked at commit fails after every statement succeeded.
    sql(
        &pool,
        "CREATE FUNCTION reject_commit() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'fixture'; END; $$",
    )
    .await;
    sql(
        &pool,
        "CREATE CONSTRAINT TRIGGER reject_commit AFTER INSERT ON workload_events
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION reject_commit()",
    )
    .await;
    assert_eq!(
        send(&app, submit()).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(counts(&pool).await, (0, 0, 0));
    assert_eq!(probe.value(events, &[]), None);
    assert_eq!(probe.value(storage, &append("error")), Some(2.0));
    assert_eq!(
        probe.value("fabric.commands", &[("outcome", "accepted")]),
        None
    );
    sql(&pool, "DROP TRIGGER reject_commit ON workload_events").await;

    assert_eq!(send(&app, submit()).await.0, StatusCode::CREATED);
    assert_eq!(send(&app, submit()).await.0, StatusCode::CREATED);
    let stale = manifest_request(
        Method::PUT,
        "ledger",
        "ledger-team",
        Uuid::new_v4(),
        Some(7),
    );
    assert_eq!(send(&app, stale).await.0, StatusCode::CONFLICT);
    let register = post(r#"{"name":"ledger","owner":"ledger-team"}"#);
    assert_eq!(send(&app, register).await.0, StatusCode::CONFLICT);
    for (command, outcome, expected) in [
        ("submit", "failed", 2.0),
        ("submit", "accepted", 1.0),
        ("submit", "replayed", 1.0),
        ("update", "stale_version", 1.0),
        ("register", "conflict", 1.0),
    ] {
        let labels = [("command", command), ("outcome", outcome)];
        assert_eq!(
            probe.value("fabric.commands", &labels),
            Some(expected),
            "{command} {outcome}"
        );
    }
    let submitted = [("event_type", "WorkloadManifestSubmitted")];
    assert_eq!(probe.value(events, &submitted), Some(1.0));
    assert_eq!(probe.value(events, &[]), Some(1.0));
    assert_in_inventory(&probe.series());
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn attempts_count_after_their_commit_and_logical_executions_count_once(pool: PgPool) {
    let probe = Probe::new();
    let database = measured(&pool, &probe);
    probe.metrics.initialize_worker();
    let attempts = |outcome| probe.value(ATTEMPTS, &[("outcome", outcome)]).unwrap();
    let completed = |outcome| probe.value(COMPLETED, &[("outcome", outcome)]).unwrap();
    seed(&database).await;
    database.dispatch(3).await.unwrap();
    assert_eq!(probe.value("fabric.execution.dispatched", &[]), Some(1.0));

    // Rolled back: the effect and its receipt fail together.
    let worker = Uuid::new_v4();
    let (job, _) = database
        .claim_traced(worker, lease())
        .await
        .unwrap()
        .unwrap();
    sql(
        &pool,
        "ALTER TABLE execution_receipts ADD CONSTRAINT reject_fixture CHECK (false)",
    )
    .await;
    let effect = || LocalReconcile.execute(&job);
    let refused = database.settle(job.lease, effect().await, retry()).await;
    assert!(refused.is_err());
    assert_eq!((attempts("commit_failed"), attempts("applied")), (1.0, 0.0));
    assert_eq!(completed("succeeded"), 0.0);
    sql(
        &pool,
        "ALTER TABLE execution_receipts DROP CONSTRAINT reject_fixture",
    )
    .await;

    // Fenced: another owner's generation may not complete this job.
    expire(&pool).await;
    assert!(!database.renew(job.lease, lease()).await.unwrap());
    assert!(
        !database
            .settle(job.lease, effect().await, retry())
            .await
            .unwrap()
    );
    assert_eq!((attempts("fenced"), attempts("applied")), (1.0, 0.0));
    assert_eq!(completed("succeeded"), 0.0);
    assert_eq!(database.recover_expired(retry()).await.unwrap(), 1);
    assert_eq!(attempts("retry_scheduled"), 1.0);
    let recoveries = [("outcome", "retry_scheduled")];
    assert_eq!(
        probe.value("fabric.execution.lease.recoveries", &recoveries),
        Some(1.0)
    );
    assert_eq!(
        probe.value("fabric.execution.lease.renewals", &[("outcome", "lost")]),
        Some(1.0)
    );

    // Two attempts, one success, one logical execution.
    make_due(&pool).await;
    attempt(&database, Some(Failure::TransientStorage)).await;
    make_due(&pool).await;
    attempt(&database, None).await;
    assert_eq!(attempts("retry_scheduled"), 2.0);
    assert_eq!((attempts("applied"), completed("succeeded")), (1.0, 1.0));
    assert_eq!(completed("dead_lettered"), 0.0);
    let receipts: i64 = scalar(&pool, "SELECT count(*) FROM execution_receipts").await;
    assert_eq!(receipts as f64, attempts("applied"));
    // The first start was counted once, although the job was claimed three times.
    assert_eq!(probe.value("fabric.execution.sli.starts", &[]), Some(1.0));
    assert_eq!(probe.value("fabric.execution.queue.wait", &[]), Some(1.0));
    assert_in_inventory(&probe.series());
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn dead_letters_requeues_superseded_work_and_late_starts_are_distinguished(pool: PgPool) {
    let probe = Probe::new();
    let database = measured(&pool, &probe);
    seed(&database).await;
    sqlx::query("UPDATE execution_outbox SET created_at = clock_timestamp() - $1::bigint * interval '1 millisecond'")
        .bind((QUEUE_THRESHOLD + Duration::from_secs(1)).as_millis() as i64)
        .execute(&pool)
        .await
        .unwrap();
    database.dispatch(1).await.unwrap();
    attempt(&database, Some(Failure::TransientStorage)).await;
    let late = [("timeliness", "beyond")];
    assert_eq!(probe.value("fabric.execution.sli.starts", &late), Some(1.0));
    let dead = [("outcome", "dead_lettered")];
    assert_eq!(probe.value(COMPLETED, &dead), Some(1.0));

    // The failure stays counted. The requeued success is a second terminal outcome of one job.
    let job: Uuid = scalar(&pool, "SELECT job_id FROM execution_jobs").await;
    assert!(database.requeue(job).await.unwrap());
    WorkloadCommands::new(database.clone())
        .update(
            "ledger".into(),
            manifest("next-team", Environment::Staging),
            1,
            identity(),
        )
        .await
        .unwrap();
    let older = database
        .claim_traced(Uuid::new_v4(), lease())
        .await
        .unwrap();
    let (older, _) = older.unwrap();
    database.dispatch(1).await.unwrap();
    attempt(&database, None).await;
    let effect = LocalReconcile.execute(&older).await;
    assert!(database.settle(older.lease, effect, retry()).await.unwrap());
    assert_eq!(probe.value(COMPLETED, &dead), Some(1.0));
    let succeeded = [("outcome", "succeeded")];
    assert_eq!(probe.value(COMPLETED, &succeeded), Some(2.0));
    let superseded = [("outcome", "superseded")];
    assert_eq!(probe.value(ATTEMPTS, &superseded), Some(1.0));
    let within = [("timeliness", "within")];
    assert_eq!(
        probe.value("fabric.execution.sli.starts", &within),
        Some(1.0)
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn state_gauges_match_durable_rows_and_are_identical_in_every_replica(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let jobs: &[(&str, i64)] = &[
        ("pending", 3),
        ("running", 2),
        ("retry_scheduled", 4),
        ("dead_lettered", 1),
    ];
    let commands = WorkloadCommands::new(database.clone());
    for index in 0..12 {
        let mut intent = manifest("ledger-team", Environment::Staging);
        intent.workload.name = Slug::parse(format!("ledger-{index}")).unwrap();
        commands.submit(intent, identity()).await.unwrap();
        if index == 9 {
            assert_eq!(database.dispatch(1).await.unwrap(), 10);
        }
    }
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT job_id FROM execution_jobs ORDER BY job_id")
        .fetch_all(&pool)
        .await
        .unwrap();
    let mut states = jobs
        .iter()
        .flat_map(|(state, count)| std::iter::repeat_n(*state, *count as usize));
    for id in ids {
        let state = states.next().unwrap();
        // The table's own constraints validate each simulated state.
        let statement = match state {
            "running" => {
                "UPDATE execution_jobs SET state = 'running', attempt_count = 1, lease_owner = gen_random_uuid(),
                 lease_expires_at = clock_timestamp() + interval '1 hour' WHERE job_id = $1"
            }
            "dead_lettered" => {
                "UPDATE execution_jobs SET state = 'dead_lettered', attempt_count = 1, error_class = 'permanent_handler',
                 completed_at = clock_timestamp() WHERE job_id = $1"
            }
            "retry_scheduled" => {
                "UPDATE execution_jobs SET state = 'retry_scheduled', attempt_count = 1, attempt_limit = 2,
                 max_attempts = 2, error_class = 'transient_storage',
                 eligible_at = clock_timestamp() + interval '1 hour' WHERE job_id = $1"
            }
            _ => {
                "UPDATE execution_jobs SET eligible_at = clock_timestamp() - interval '90 seconds' WHERE job_id = $1"
            }
        };
        sqlx::query(statement)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
    sql(
        &pool,
        "UPDATE execution_outbox SET created_at = clock_timestamp() - interval '40 seconds' WHERE dispatched_at IS NULL",
    )
    .await;

    let replicas = [Probe::new(), Probe::new()];
    for probe in &replicas {
        let feed = StateFeed::default();
        probe.metrics.observe_state(&feed, Duration::from_secs(60));
        let mut sweep = ProjectionSweep::default();
        let sample = measured(&pool, probe).sample_state(&mut sweep).await;
        feed.publish(Some(sample.unwrap()));
        // A worker replica in the same deployment exports none of these.
        for (state, expected) in jobs {
            assert_eq!(
                probe.value("fabric.execution.jobs", &[("state", state)]),
                Some(*expected as f64),
                "{state}"
            );
        }
        assert_eq!(
            probe.value("fabric.execution.outbox.pending", &[]),
            Some(2.0)
        );
        let age = |queue| {
            probe
                .value("fabric.execution.oldest.age", &[("queue", queue)])
                .unwrap()
        };
        assert!((40.0..60.0).contains(&age("outbox")));
        assert!((90.0..110.0).contains(&age("jobs")));
        assert_eq!(probe.value("fabric.database.available", &[]), Some(1.0));
        assert_eq!(
            probe.value("fabric.projection.discrepancies", &[]),
            Some(0.0)
        );
        assert_in_inventory(&probe.series());
    }
    let worker = Probe::new();
    worker.metrics.initialize_worker();
    let _ = measured(&pool, &worker).dispatch(1).await.unwrap();
    for name in ["fabric.execution.jobs", "fabric.execution.outbox.pending"] {
        assert_eq!(worker.value(name, &[]), None);
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn sampling_is_bounded_and_recovers_after_storage_blocks_it(pool: PgPool) {
    let probe = Probe::new();
    let database = measured(&pool, &probe);
    let feed = StateFeed::default();
    probe.metrics.observe_state(&feed, Duration::from_secs(60));
    let available = || probe.value("fabric.database.available", &[]);
    let sampling = tokio::spawn({
        let (database, feed) = (database.clone(), feed.clone());
        async move {
            database
                .sample_periodically(Duration::from_millis(50), feed)
                .await;
        }
    });
    let wait = |expected: f64| {
        let available = &available;
        async move {
            timeout(Duration::from_secs(10), async {
                while available() != Some(expected) {
                    sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("availability did not change");
        }
    };
    wait(1.0).await;
    let mut blocker = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE execution_jobs IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let start = Instant::now();
    wait(0.0).await;
    assert!(start.elapsed() < Duration::from_secs(5));
    // A sampler that only gave up on its side would leave one blocked session for every sample.
    let failed = || {
        let labels = [("operation", "state_sample"), ("outcome", "error")];
        probe.count("fabric.db.operation.duration", &labels)
    };
    timeout(Duration::from_secs(20), async {
        while failed() < 3.0 {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("sampling stopped during the outage");
    let waiting: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_locks WHERE relation = 'execution_jobs'::regclass AND NOT granted",
    )
    .fetch_one(&mut *blocker)
    .await
    .unwrap();
    assert!(waiting <= 1, "{waiting}");
    blocker.rollback().await.unwrap();
    wait(1.0).await;
    sampling.abort();
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn projection_consistency_is_measured_against_durable_history(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let commands = WorkloadCommands::new(database.clone());
    for name in ["alpha", "beta", "gamma", "delta"] {
        commands
            .register(name.into(), "team".into(), Uuid::new_v4())
            .await
            .unwrap();
    }
    let mut sweep = ProjectionSweep::default();
    let sample = database.sample_state(&mut sweep).await.unwrap();
    assert_eq!(
        sample.discrepancies,
        Some([("missing", 0), ("behind", 0), ("ahead", 0)])
    );
    sql(&pool, "DELETE FROM workload_projection WHERE name = 'beta'").await;
    sql(
        &pool,
        "UPDATE workload_projection SET stream_version = 9 WHERE name = 'gamma'",
    )
    .await;
    sql(
        &pool,
        "INSERT INTO workload_projection VALUES ('orphan', 'team', NULL, 1)",
    )
    .await;
    let sample = database.sample_state(&mut sweep).await.unwrap();
    assert_eq!(
        sample.discrepancies,
        Some([("missing", 1), ("behind", 0), ("ahead", 2)])
    );
    assert_eq!(database.rebuild_projection().await.unwrap(), 4);
    let sample = database.sample_state(&mut sweep).await.unwrap();
    assert_eq!(
        sample.discrepancies,
        Some([("missing", 0), ("behind", 0), ("ahead", 0)])
    );

    // More streams than one sample covers: nothing is claimed until the sweep is complete.
    sqlx::query(
        "INSERT INTO workload_projection SELECT 'many-' || lpad(i::text, 5, '0'), 'team', NULL, 1
         FROM generate_series(1, $1) i",
    )
    .bind(SWEEP_STREAMS as i32 * 2)
    .execute(&pool)
    .await
    .unwrap();
    let mut sweep = ProjectionSweep::default();
    let first = database.sample_state(&mut sweep).await.unwrap();
    let found = first.discrepancies.unwrap()[2].1;
    assert!(found > 0 && found < SWEEP_STREAMS * 2);
    for _ in 0..2 {
        database.sample_state(&mut sweep).await.unwrap();
    }
    let complete = database.sample_state(&mut sweep).await.unwrap();
    assert_eq!(
        complete.discrepancies.unwrap()[2],
        ("ahead", SWEEP_STREAMS * 2)
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn administrative_outcomes_are_durable_totals(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let start = tokio::time::Instant::now();
    use OperationOutcome::*;
    let record = |operation, outcomes: &'static [OperationOutcome]| {
        database.record_operation(operation, outcomes, start)
    };
    record(Operation::CostAllocation, &[Succeeded, Succeeded, Replayed]).await;
    record(Operation::CostAllocation, &[ReconciliationFailed]).await;
    record(Operation::ProjectionRebuild, &[Failed]).await;
    let probe = Probe::new();
    let feed = StateFeed::default();
    probe.metrics.observe_state(&feed, Duration::from_secs(60));
    // A new process reads the totals that earlier processes recorded.
    let sample = measured(&pool, &probe)
        .sample_state(&mut ProjectionSweep::default())
        .await;
    feed.publish(Some(sample.unwrap()));
    for (operation, outcome, expected) in [
        ("cost_allocation", "succeeded", 2.0),
        ("cost_allocation", "replayed", 1.0),
        ("cost_allocation", "reconciliation_failed", 1.0),
        ("projection_rebuild", "failed", 1.0),
    ] {
        let labels = [("operation", operation), ("outcome", outcome)];
        assert_eq!(probe.value("fabric.operations", &labels), Some(expected));
    }
    assert_in_inventory(&probe.series());
    // Failures that never happened start at zero, so a rule can see the first one.
    let labels = [("operation", "cost_import"), ("outcome", "failed")];
    assert_eq!(probe.value("fabric.operations", &labels), Some(0.0));
    let duration = "fabric.operations.last.duration";
    assert_eq!(probe.value(duration, &labels), None);
    for statement in [
        "INSERT INTO operation_totals VALUES ('private-name', 'succeeded', 1, 0)",
        "INSERT INTO operation_totals VALUES ('cost_import', 'private-detail', 1, 0)",
        "INSERT INTO operation_totals VALUES ('cost_import', 'succeeded', 0, 0)",
    ] {
        assert!(sqlx::query(statement).execute(&pool).await.is_err());
    }
    // Every name the code can write is accepted.
    for operation in Operation::ALL {
        database
            .record_operation(*operation, OperationOutcome::ALL, start)
            .await;
    }
    let rows: i64 = scalar(&pool, "SELECT count(*) FROM operation_totals").await;
    assert_eq!(
        rows as usize,
        Operation::ALL.len() * OperationOutcome::ALL.len()
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn governance_outcomes_separate_rejections_from_failures(pool: PgPool) {
    let probe = Probe::new();
    let targets = || -> Targets { serde_json::from_slice(super::planning::AZURE_TARGETS).unwrap() };
    let violating = governance::shared_keys_allowed();
    let _ = governed(&pool, TEMPLATE, governance::bundle(|_| {})).await;
    let app = |template: &[u8]| {
        platform_api::governed_app(
            measured(&pool, &probe),
            Duration::from_secs(1),
            mode(),
            Some(Planner::new(targets(), template).unwrap()),
            Some(Governor::new(governance::bundle(|_| {}))),
        )
    };
    let blocked_app = app(&violating);
    let plan = governance::plan(&pool, &blocked_app).await;
    let blocked = governance::evaluate(&blocked_app, &plan).await;
    let approval = governance::approve_request(&plan, &blocked);
    governance::refused(&blocked_app, APPROVER, approval, "governance_blocked").await;
    let (exception, allowed) = governance::exempted(&blocked_app, &plan, 600).await;
    let approval = governance::approve(&blocked_app, &plan, &allowed).await;
    sql(
        &pool,
        "UPDATE azure_infrastructure_approvals SET expires_at_ms = 1",
    )
    .await;
    let expired = governance::consume(&plan, &approval);
    governance::refused(&blocked_app, OPERATOR, expired, "azure_approval_expired").await;
    let revoke = governance::decision(&exception, "revoke");
    super::planning::request(&blocked_app, EXCEPTION_APPROVER, revoke, StatusCode::OK).await;

    let operations = "fabric.governance.operations";
    for (operation, outcome, expected) in [
        ("plan_create", "succeeded", 1.0),
        ("policy_evaluate", "succeeded", 3.0),
        ("approval_issue", "blocked", 1.0),
        ("approval_issue", "succeeded", 1.0),
        ("approval_validate", "expired", 1.0),
        ("exception_request", "succeeded", 1.0),
        ("exception_decide", "succeeded", 2.0),
    ] {
        let labels = [("operation", operation), ("outcome", outcome)];
        assert_eq!(
            probe.value(operations, &labels),
            Some(expected),
            "{operation} {outcome}"
        );
    }
    assert_eq!(probe.value(operations, &[("outcome", "failed")]), None);
    let decisions = "fabric.governance.decisions";
    assert_eq!(
        probe.value(decisions, &[("decision", "blocked")]),
        Some(2.0)
    );
    assert_eq!(
        probe.value(decisions, &[("decision", "allowed")]),
        Some(1.0)
    );
    for transition in ["requested", "approved", "revoked"] {
        assert_eq!(
            probe.value(
                "fabric.governance.exception.transitions",
                &[("transition", transition)]
            ),
            Some(1.0)
        );
    }
    // Rejections are client outcomes and leave the availability indicator untouched.
    assert_eq!(
        probe.value("fabric.api.sli.requests", &[("result", "bad")]),
        None
    );

    // Evidence that cannot be stored fails the operation and is counted as such.
    sql(
        &pool,
        "ALTER TABLE audit_evidence ADD CONSTRAINT fixture_reject CHECK (sequence < 0) NOT VALID",
    )
    .await;
    let path = format!("{}/policy-evaluations", super::planning::plan_path(&plan));
    let request = super::planning::json_post(&path, json!({}));
    super::planning::request(
        &blocked_app,
        EVALUATOR,
        request,
        StatusCode::INTERNAL_SERVER_ERROR,
    )
    .await;
    let failed = [("operation", "policy_evaluate"), ("outcome", "failed")];
    assert_eq!(probe.value(operations, &failed), Some(1.0));
    assert_eq!(
        probe.value("fabric.evidence.failures", &[("reason", "storage")]),
        Some(1.0)
    );
    assert_eq!(probe.value(decisions, &[]), Some(3.0));
    let series = probe.series();
    assert_in_inventory(&series);
    let exported = format!("{series:?}");
    for private in ["ledger", "Synthetic migration client", &plan.id, &exception] {
        assert!(!exported.contains(private), "{private}");
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn an_unreachable_collector_changes_no_durable_outcome(pool: PgPool) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let config = TelemetryConfig {
        mode: TelemetryMode::Otlp { endpoint },
        sample_ratio: 1.0,
        export_timeout: Duration::from_millis(100),
        queue_size: 64,
        metric_interval: Duration::from_millis(500),
        state_interval: Duration::from_millis(500),
    };
    // Connections are accepted by the kernel and never served.
    let telemetry = Telemetry::start("platform-test", &config).unwrap();
    let database = Postgres::new(pool.clone()).with_metrics(telemetry.metrics());
    let app = platform_api::app(database.clone(), Duration::from_secs(1));
    let trace = new_trace();
    assert_eq!(submit_in_trace(&app, &trace).await, StatusCode::CREATED);
    database.dispatch(4).await.unwrap();
    assert!(attempt(&database, None).await.1);
    assert_eq!(
        ok_body(&app, "/v1/workloads/ledger/execution").await["state"],
        "succeeded"
    );
    assert!(!telemetry.shutdown(Duration::from_secs(5)).await);
    drop(listener);
    // Readiness and commands do not depend on an exporter that is already gone.
    assert_eq!(send(&app, get("/health/ready")).await.0, StatusCode::OK);
    let update = manifest_request(
        Method::PUT,
        "ledger",
        "ledger-team",
        Uuid::new_v4(),
        Some(1),
    );
    assert_eq!(send(&app, update).await.0, StatusCode::OK);
    assert_eq!(counts(&pool).await, (2, 2, 1));
}
