use platform_application::execution::{
    ExecutionHandler, ExecutionStore, LocalReconcile, RetryPolicy, reconcile,
};
use platform_domain::execution::Failure;

use super::*;

pub(super) fn retry() -> RetryPolicy {
    RetryPolicy::new(Duration::from_secs(30), Duration::from_secs(60)).unwrap()
}

pub(super) fn lease() -> Duration {
    Duration::from_secs(30)
}

pub(super) async fn sql(pool: &PgPool, statement: &'static str) {
    sqlx::query(statement).execute(pool).await.unwrap();
}

pub(super) async fn scalar<T>(pool: &PgPool, statement: &'static str) -> T
where
    T: for<'row> sqlx::Decode<'row, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
{
    sqlx::query_scalar(statement).fetch_one(pool).await.unwrap()
}

pub(super) async fn seed(database: &Postgres) -> (Uuid, CommandIdentity) {
    let identity = identity();
    let result = WorkloadCommands::new(database.clone())
        .submit(manifest("ledger-team", Environment::Development), identity)
        .await
        .unwrap();
    (result.record.event_id, identity)
}

#[sqlx::test(migrations = false)]
#[ignore = "requires disposable PostgreSQL"]
async fn outbox_is_atomic_and_upgrade_skips_historical_intent(pool: PgPool) {
    MIGRATOR.run_to(2, &pool).await.unwrap();
    let historic = identity();
    let event_id = Uuid::new_v4();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO workload_command_receipts VALUES ($1, $2, $3)")
        .bind(historic.command_id)
        .bind(json!({"request_version":1,"intent":"submit","expected_version":0,"name":"ledger","owner":"ledger-team","environment":"development"}))
        .bind(event_id).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO workload_events (event_id, stream_id, stream_version, event_type, event_schema_version, command_id, correlation_id, payload) VALUES ($1, 'ledger', 1, 'WorkloadManifestSubmitted', 1, $2, $3, $4)")
        .bind(event_id).bind(historic.command_id).bind(historic.correlation_id).bind(json!({"owner":"ledger-team","environment":"development"}))
        .execute(&mut *tx).await.unwrap();
    sqlx::query(
        "INSERT INTO workload_projection VALUES ('ledger', 'ledger-team', 'development', 1)",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let database = Postgres::new(pool.clone());
    assert!(!database.has_execution_schema().await.unwrap());
    database.migrate().await.unwrap();
    assert!(database.has_execution_schema().await.unwrap());
    let commands = WorkloadCommands::new(database.clone());
    let replay = commands
        .submit(manifest("ledger-team", Environment::Development), historic)
        .await
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.record.event_id, event_id);
    assert_eq!(database.dispatch(4).await.unwrap(), 0);
    assert_eq!(
        ok_body(&test_router(&pool), "/v1/workloads/ledger/execution").await["state"],
        "no_execution"
    );

    sql(
        &pool,
        "ALTER TABLE execution_outbox ADD CONSTRAINT reject_fixture CHECK (false)",
    )
    .await;
    let update_id = identity();
    let update = manifest("next-team", Environment::Staging);
    assert!(
        commands
            .update("ledger".into(), update.clone(), 1, update_id)
            .await
            .is_err()
    );
    assert_eq!(counts(&pool).await, (1, 1, 1));
    assert_eq!(
        scalar::<i64>(&pool, "SELECT count(*) FROM execution_outbox").await,
        0
    );
    assert_eq!(
        scalar::<i64>(&pool, "SELECT stream_version FROM workload_projection").await,
        1
    );
    sql(
        &pool,
        "ALTER TABLE execution_outbox DROP CONSTRAINT reject_fixture",
    )
    .await;
    let result = commands
        .update("ledger".into(), update.clone(), 1, update_id)
        .await
        .unwrap();
    assert!(!result.replayed);
    assert!(
        commands
            .update("ledger".into(), update, 1, update_id)
            .await
            .unwrap()
            .replayed
    );
    assert_eq!(
        scalar::<Uuid>(&pool, "SELECT source_event_id FROM execution_outbox").await,
        result.record.event_id
    );
    assert_eq!(database.rebuild_projection().await.unwrap(), 1);
    commands
        .register("legacy".into(), "legacy-team".into(), Uuid::new_v4())
        .await
        .unwrap();
    assert_eq!(
        scalar::<i64>(&pool, "SELECT count(*) FROM execution_outbox").await,
        1
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn dispatch_partitions_work_and_rolls_back_job_creation(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let (source, _) = seed(&database).await;
    sql(
        &pool,
        "ALTER TABLE execution_jobs ADD CONSTRAINT reject_fixture CHECK (false)",
    )
    .await;
    assert!(database.dispatch(4).await.is_err());
    assert!(scalar::<bool>(&pool, "SELECT dispatched_at IS NULL FROM execution_outbox").await);
    assert_eq!(
        scalar::<i64>(&pool, "SELECT count(*) FROM execution_jobs").await,
        0
    );
    sql(
        &pool,
        "ALTER TABLE execution_jobs DROP CONSTRAINT reject_fixture",
    )
    .await;
    let (one, two) = tokio::join!(database.dispatch(4), database.dispatch(4));
    assert_eq!(one.unwrap() + two.unwrap(), 1);
    let job = scalar::<Uuid>(&pool, "SELECT job_id FROM execution_jobs").await;
    assert_eq!(
        job,
        scalar::<Uuid>(&pool, "SELECT message_id FROM execution_outbox").await
    );
    assert_eq!(
        source,
        scalar::<Uuid>(&pool, "SELECT source_event_id FROM execution_job_status").await
    );
    assert_eq!(database.dispatch(4).await.unwrap(), 0);
    sql(&pool, "DELETE FROM execution_jobs").await;
    let (normal, repair) = tokio::join!(database.dispatch(4), reconcile(&database, 4, retry()));
    assert_eq!(normal.unwrap(), 0);
    assert_eq!(repair.unwrap().restored, 1);
    assert_eq!(
        scalar::<Uuid>(&pool, "SELECT job_id FROM execution_jobs").await,
        job
    );
    assert_eq!(reconcile(&database, 4, retry()).await.unwrap().restored, 0);
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn leases_fence_stale_workers_and_requeue_preserves_attempts(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    seed(&database).await;
    database.dispatch(2).await.unwrap();
    let (one, two) = tokio::join!(
        database.claim(Uuid::new_v4(), lease()),
        database.claim(Uuid::new_v4(), lease())
    );
    let (one, two) = (one.unwrap(), two.unwrap());
    assert_ne!(one.is_some(), two.is_some());
    let first = one.or(two).unwrap();
    let expires: i64 = scalar(
        &pool,
        "SELECT lease_expires_at_ms FROM execution_job_status",
    )
    .await;
    assert!(
        database
            .renew(first.lease, Duration::from_secs(60))
            .await
            .unwrap()
    );
    assert!(
        scalar::<i64>(
            &pool,
            "SELECT lease_expires_at_ms FROM execution_job_status"
        )
        .await
            > expires
    );

    sql(
        &pool,
        "UPDATE execution_jobs SET lease_expires_at = clock_timestamp() - interval '1 second'",
    )
    .await;
    assert!(!database.renew(first.lease, lease()).await.unwrap());
    assert!(
        !database
            .settle(first.lease, LocalReconcile.execute(&first).await, retry())
            .await
            .unwrap()
    );
    let (one, two) = tokio::join!(
        database.recover_expired(retry()),
        database.recover_expired(retry())
    );
    assert_eq!(one.unwrap() + two.unwrap(), 1);
    assert!(
        database
            .claim(Uuid::new_v4(), lease())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        scalar::<String>(&pool, "SELECT state FROM execution_jobs").await,
        "retry_scheduled"
    );
    sql(
        &pool,
        "UPDATE execution_jobs SET eligible_at = clock_timestamp() - interval '1 second'",
    )
    .await;
    // Even if an operator assigns the same worker identity on restart, the generation changes.
    let second = database
        .claim(first.lease.worker_id, lease())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.lease.generation, 2);
    assert!(
        !database
            .settle(first.lease, Err(Failure::PermanentHandler), retry())
            .await
            .unwrap()
    );
    assert!(!database.renew(first.lease, lease()).await.unwrap());
    assert!(
        database
            .settle(second.lease, Err(Failure::TransientStorage), retry())
            .await
            .unwrap()
    );
    assert_eq!(
        scalar::<String>(&pool, "SELECT state FROM execution_jobs").await,
        "dead_lettered"
    );
    assert!(database.requeue(first.lease.job_id).await.unwrap());
    assert!(!database.requeue(first.lease.job_id).await.unwrap());
    let third = database
        .claim(Uuid::new_v4(), lease())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(third.lease.generation, 3);
    assert!(
        database
            .settle(third.lease, LocalReconcile.execute(&third).await, retry())
            .await
            .unwrap()
    );
    let attempts: Vec<String> =
        sqlx::query_scalar("SELECT outcome FROM execution_attempts ORDER BY generation")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(attempts, ["retry_scheduled", "dead_lettered", "succeeded"]);
    assert!(!database.requeue(first.lease.job_id).await.unwrap());
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn effect_receipt_and_ack_are_atomic_and_old_versions_cannot_overwrite(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    seed(&database).await;
    database.dispatch(4).await.unwrap();
    let old = database
        .claim(Uuid::new_v4(), lease())
        .await
        .unwrap()
        .unwrap();
    WorkloadCommands::new(database.clone())
        .update(
            "ledger".into(),
            manifest("new-team", Environment::Production),
            1,
            identity(),
        )
        .await
        .unwrap();
    database.dispatch(4).await.unwrap();
    let new = database
        .claim(Uuid::new_v4(), lease())
        .await
        .unwrap()
        .unwrap();
    sql(
        &pool,
        "ALTER TABLE execution_receipts ADD CONSTRAINT reject_fixture CHECK (false)",
    )
    .await;
    assert!(
        database
            .settle(new.lease, LocalReconcile.execute(&new).await, retry())
            .await
            .is_err()
    );
    assert_eq!(
        scalar::<i64>(&pool, "SELECT count(*) FROM workload_desired_state").await,
        0
    );
    assert_eq!(
        scalar::<i64>(&pool, "SELECT count(*) FROM execution_receipts").await,
        0
    );
    assert_eq!(
        scalar::<i64>(
            &pool,
            "SELECT count(*) FROM execution_attempts WHERE outcome = 'running'"
        )
        .await,
        2
    );
    sql(
        &pool,
        "ALTER TABLE execution_receipts DROP CONSTRAINT reject_fixture",
    )
    .await;
    assert!(
        database
            .settle(new.lease, LocalReconcile.execute(&new).await, retry())
            .await
            .unwrap()
    );
    // This simulates losing the commit response. The same token cannot perform a second effect.
    assert!(
        !database
            .settle(new.lease, LocalReconcile.execute(&new).await, retry())
            .await
            .unwrap()
    );
    assert!(
        database
            .settle(old.lease, LocalReconcile.execute(&old).await, retry())
            .await
            .unwrap()
    );
    assert_eq!(
        scalar::<Uuid>(&pool, "SELECT job_id FROM workload_desired_state").await,
        new.lease.job_id
    );
    assert_eq!(
        scalar::<i64>(
            &pool,
            "SELECT count(*) FROM execution_receipts WHERE disposition = 'superseded'"
        )
        .await,
        1
    );
    sql(&pool, "DELETE FROM workload_desired_state").await;
    let (one, two) = tokio::join!(
        reconcile(&database, 4, retry()),
        reconcile(&database, 4, retry())
    );
    assert_eq!(one.unwrap().repaired + two.unwrap().repaired, 1);
    assert_eq!(
        scalar::<i64>(&pool, "SELECT count(*) FROM execution_receipts").await,
        2
    );
    assert_eq!(
        scalar::<i64>(&pool, "SELECT stream_version FROM workload_desired_state").await,
        2
    );

    WorkloadCommands::new(database.clone())
        .update(
            "ledger".into(),
            manifest("third-team", Environment::Staging),
            2,
            identity(),
        )
        .await
        .unwrap();
    database.dispatch(4).await.unwrap();
    let newest = database
        .claim(Uuid::new_v4(), lease())
        .await
        .unwrap()
        .unwrap();
    sql(&pool, "DELETE FROM workload_desired_state").await;
    let (normal, repair) = tokio::join!(
        database.settle(newest.lease, LocalReconcile.execute(&newest).await, retry()),
        reconcile(&database, 4, retry()),
    );
    assert!(normal.unwrap());
    assert!(repair.unwrap().repaired <= 1);
    assert_eq!(
        scalar::<i64>(&pool, "SELECT stream_version FROM workload_desired_state").await,
        3
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn retry_scheduling_rolls_back_as_one_unit_and_expiration_repairs_it(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    seed(&database).await;
    database.dispatch(3).await.unwrap();
    let job = database
        .claim(Uuid::new_v4(), lease())
        .await
        .unwrap()
        .unwrap();
    sql(
        &pool,
        "CREATE FUNCTION interrupt_retry() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN PERFORM pg_advisory_xact_lock(4173201::bigint); RETURN NEW; END; $$",
    )
    .await;
    sql(
        &pool,
        "CREATE TRIGGER interrupt_retry BEFORE UPDATE ON execution_jobs FOR EACH ROW
        WHEN (NEW.state = 'retry_scheduled') EXECUTE FUNCTION interrupt_retry()",
    )
    .await;
    let mut blocker = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(4173201::bigint)")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let settling = tokio::spawn({
        let database = database.clone();
        async move {
            database
                .settle(job.lease, Err(Failure::TransientStorage), retry())
                .await
        }
    });
    let backend = timeout(Duration::from_secs(10), async {
        loop {
            let pid: Option<i32> = sqlx::query_scalar(
                "SELECT pid FROM pg_locks
                WHERE locktype = 'advisory' AND classid = 0 AND objid = 4173201 AND NOT granted
                AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
            )
            .fetch_optional(&pool)
            .await
            .unwrap();
            if let Some(pid) = pid {
                break pid;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("retry transaction did not reach the fixture lock");
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT pg_terminate_backend($1)")
            .bind(backend)
            .fetch_one(&pool)
            .await
            .unwrap()
    );
    assert!(settling.await.unwrap().is_err());
    blocker.rollback().await.unwrap();
    assert_eq!(
        scalar::<String>(&pool, "SELECT outcome FROM execution_attempts").await,
        "running"
    );
    assert_eq!(
        scalar::<String>(&pool, "SELECT state FROM execution_jobs").await,
        "running"
    );
    sql(&pool, "DROP TRIGGER interrupt_retry ON execution_jobs").await;
    sql(
        &pool,
        "UPDATE execution_jobs SET lease_expires_at = clock_timestamp() - interval '1 second'",
    )
    .await;
    assert_eq!(reconcile(&database, 3, retry()).await.unwrap().expired, 1);
    assert_eq!(
        scalar::<String>(&pool, "SELECT error_class FROM execution_attempts").await,
        "lease_expired"
    );
    assert_eq!(
        scalar::<String>(&pool, "SELECT state FROM execution_jobs").await,
        "retry_scheduled"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn execution_http_exposes_bounded_history_and_sanitized_dead_letters(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let (event, command) = seed(&database).await;
    let router = test_router(&pool);
    let status = "/v1/workloads/ledger/execution";
    assert_eq!(ok_body(&router, status).await["state"], "accepted");
    sql(
        &pool,
        "UPDATE execution_outbox SET message_type = 'private-fixture-marker'",
    )
    .await;
    database.dispatch(4).await.unwrap();
    assert_eq!(ok_body(&router, status).await["state"], "pending");
    let job = database
        .claim(Uuid::new_v4(), lease())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.correlation_id, command.correlation_id);
    assert_eq!(ok_body(&router, status).await["state"], "running");
    let permanent = LocalReconcile.execute(&job).await;
    assert!(matches!(permanent, Err(Failure::UnsupportedHandler)));
    assert!(
        database
            .settle(job.lease, permanent, retry())
            .await
            .unwrap()
    );
    let job_path = format!("/v1/jobs/{}", job.lease.job_id);
    let job_detail = ok_body(&router, &job_path).await;
    assert_eq!(job_detail["source_event_id"], event.to_string());
    assert_eq!(
        job_detail["correlation_id"],
        command.correlation_id.to_string()
    );
    assert_eq!(job_detail["state"], "dead_lettered");
    assert_eq!(job_detail["error_class"], "unsupported_handler");
    assert!(!job_detail.to_string().contains("private-fixture-marker"));
    assert_eq!(
        ok_body(&router, "/v1/jobs/dead-letter?limit=1").await["jobs"][0],
        job_detail
    );
    assert_eq!(
        ok_body(&router, &format!("{job_path}/attempts?limit=1")).await["attempts"][0]["outcome"],
        "dead_lettered"
    );
    WorkloadCommands::new(database.clone())
        .update(
            "ledger".into(),
            manifest("next-team", Environment::Staging),
            1,
            identity(),
        )
        .await
        .unwrap();
    database.dispatch(4).await.unwrap();
    let history = "/v1/workloads/ledger/jobs";
    let first = ok_body(&router, &format!("{history}?limit=1")).await;
    assert_eq!(first["next_after_version"], 1);
    assert_eq!(first["jobs"][0], job_detail);
    let second = ok_body(&router, &format!("{history}?limit=1&after_version=1")).await;
    assert_eq!(second["jobs"][0]["stream_version"], 2);
    assert_eq!(second["next_after_version"], Value::Null);
    for (path, code, expected) in [
        (
            format!("/v1/jobs/{}", Uuid::new_v4()),
            "job_not_found",
            StatusCode::NOT_FOUND,
        ),
        (
            "/v1/jobs/not-a-uuid".into(),
            "invalid_job_id",
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("{history}?limit=51"),
            "invalid_execution_page",
            StatusCode::BAD_REQUEST,
        ),
        (
            "/v1/workloads/missing/execution".into(),
            "workload_not_found",
            StatusCode::NOT_FOUND,
        ),
    ] {
        let (actual, headers, body) = send(&router, get(&path)).await;
        assert_eq!(actual, expected);
        assert_error(&headers, &body, code);
    }
}
