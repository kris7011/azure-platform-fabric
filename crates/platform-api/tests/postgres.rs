#[path = "postgres/execution.rs"]
mod execution;
#[path = "postgres/experience.rs"]
mod experience;
#[path = "postgres/finops.rs"]
mod finops;
#[path = "postgres/governance.rs"]
mod governance;
#[path = "support/identity.rs"]
mod identity;
#[path = "postgres/planning.rs"]
mod planning;
#[path = "support/telemetry.rs"]
#[allow(dead_code)]
mod probe;
#[path = "postgres/recovery.rs"]
mod recovery;
mod support;
#[path = "postgres/telemetry.rs"]
mod telemetry;

use std::time::Duration;

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use platform_application::{
    CatalogError, CommandIdentity, EventPageRequest, WorkloadCommands, WorkloadQueries,
};
use platform_domain::{Environment, Manifest, Slug, Workload};
use platform_infrastructure::postgres::{MIGRATOR, Postgres};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

use support::{assert_error, get, post, send, yaml};

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires DATABASE_URL for disposable PostgreSQL with CREATE DATABASE privileges"]
async fn migrates_and_persists_workloads_with_atomic_conflict_handling(pool: PgPool) {
    let database = Postgres::new(pool);
    // SQLx has already applied the migrations to an isolated test database.
    database.migrate().await.unwrap();
    let timeout = Duration::from_secs(1);
    let router = platform_api::app(database.clone(), timeout);
    let path = "/v1/workloads/payments";

    let (status, _, body) = send(&router, get("/health/ready")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "status": "ready" }));

    let (status, headers, body) = send(&router, get(path)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_error(&headers, &body, "workload_not_found");

    let (first, second) = tokio::join!(
        send(&router, post(r#"{"name":"payments","owner":"checkout"}"#)),
        send(&router, post(r#"{"name":"payments","owner":"finance"}"#)),
    );
    let (created, conflict) = if first.0 == StatusCode::CREATED {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(created.0, StatusCode::CREATED);
    assert_eq!(created.1["location"], path);
    assert_eq!(created.2["name"], "payments");
    assert_eq!(conflict.0, StatusCode::CONFLICT);
    assert_error(&conflict.1, &conflict.2, "workload_exists");

    let fresh_router = platform_api::app(database, timeout);
    let (status, _, persisted) = send(&fresh_router, get(path)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(persisted, created.2);
}

fn manifest(owner: &str, environment: Environment) -> Manifest {
    Manifest {
        workload: Workload {
            name: Slug::parse("ledger".into()).unwrap(),
            owner: Slug::parse(owner.into()).unwrap(),
        },
        environment,
    }
}

fn identity() -> CommandIdentity {
    CommandIdentity {
        command_id: Uuid::new_v4(),
        correlation_id: Uuid::new_v4(),
    }
}

fn manifest_request(
    method: Method,
    name: &str,
    owner: &str,
    command_id: Uuid,
    version: Option<i64>,
) -> Request<Body> {
    let path = if method == Method::POST {
        "/v1/workload-manifests".into()
    } else {
        format!("/v1/workloads/{name}/manifest")
    };
    let mut request = yaml(
        method,
        &path,
        command_id,
        format!(
            "apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {{name: {name}, owner: {owner}}}\nspec: {{environment: staging}}\n"
        ),
    );
    if let Some(version) = version {
        request.headers_mut().insert(
            "x-expected-stream-version",
            version.to_string().parse().unwrap(),
        );
    }
    request
}

async fn ok_body(router: &Router, path: &str) -> Value {
    let (status, _, body) = send(router, get(path)).await;
    assert_eq!(status, StatusCode::OK);
    body
}

fn test_router(pool: &PgPool) -> Router {
    platform_api::app(Postgres::new(pool.clone()), Duration::from_secs(1))
}

#[sqlx::test(migrations = false)]
#[ignore = "requires disposable PostgreSQL"]
async fn upgrades_a_phase_one_database_preserving_ownership_and_history(pool: PgPool) {
    MIGRATOR.run_to(1, &pool).await.unwrap();
    sqlx::query("INSERT INTO workloads (name, owner) VALUES ('ledger', 'ledger-team'), ('reports', 'data-team')")
        .execute(&pool).await.unwrap();
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(versions, [1]);

    let database = Postgres::new(pool.clone());
    database.migrate().await.unwrap();
    let router = test_router(&pool);
    assert_eq!(
        ok_body(&router, "/v1/workloads/ledger").await,
        json!({"name":"ledger", "owner":"ledger-team"})
    );
    assert_eq!(
        ok_body(&router, "/v1/workloads/reports").await,
        json!({"name":"reports", "owner":"data-team"})
    );
    let history_path = "/v1/workloads/ledger/events";
    let initial = ok_body(&router, history_path).await;
    let event = &initial["events"][0];
    assert_eq!(initial["events"].as_array().unwrap().len(), 1);
    assert_eq!(event["stream_version"], 1);
    assert_eq!(event["event_type"], "WorkloadRegistered");
    assert_eq!(event["event_schema_version"], 1);
    assert_eq!(event["timestamp_unix_ms"], 0);
    assert_eq!(event["payload"], json!({"owner": "ledger-team"}));
    assert_eq!(event["event_id"], "1776bd19-4970-8367-acdf-cee1367942bd");
    for field in ["event_id", "command_id", "correlation_id"] {
        assert_eq!(
            event[field]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap()
                .get_version_num(),
            8
        );
    }
    database.migrate().await.unwrap();
    assert_eq!(ok_body(&router, history_path).await, initial);
    assert_eq!(database.rebuild_projection().await.unwrap(), 2);
    assert_eq!(ok_body(&router, history_path).await, initial);

    let (_, headers, body) = send(&router, get("/v1/workloads/ledger/manifest")).await;
    assert_error(&headers, &body, "manifest_not_found");
    let (status, headers, body) =
        send(&router, post(r#"{"name":"ledger","owner":"other-team"}"#)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_error(&headers, &body, "workload_exists");
    let (status, _, body) = send(
        &router,
        manifest_request(
            Method::PUT,
            "ledger",
            "ledger-team",
            Uuid::new_v4(),
            Some(1),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["stream_version"], 2);
    assert_eq!(
        ok_body(&router, history_path).await["events"][1]["event_type"],
        "WorkloadManifestSubmitted"
    );
    assert!(
        sqlx::query_scalar::<_, Option<String>>("SELECT to_regclass('public.workloads')::text")
            .fetch_one(&pool)
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn manifest_http_contract_includes_version_history_and_durable_retry(pool: PgPool) {
    let router = test_router(&pool);
    let name = "ledger";
    let manifest_path = "/v1/workloads/ledger/manifest";
    let event_path = "/v1/workloads/ledger/events";
    let correlation = Uuid::new_v4();
    let create_id = Uuid::new_v4();
    let mut request = manifest_request(Method::POST, name, "ledger-team", create_id, None);
    request
        .headers_mut()
        .insert("x-correlation-id", correlation.to_string().parse().unwrap());
    let (status, headers, original) = send(&router, request).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(headers["location"], manifest_path);
    assert_eq!(headers["idempotency-replayed"], "false");
    assert_eq!(headers["x-correlation-id"], correlation.to_string());
    assert_eq!(
        original,
        json!({"stream_version":1,"manifest":{"apiVersion":"platform.fabric/v1","kind":"Workload","metadata":{"name":"ledger","owner":"ledger-team"},"spec":{"environment":"staging"}}})
    );
    assert_eq!(ok_body(&router, manifest_path).await, original);

    let update_id = Uuid::new_v4();
    let (status, headers, updated) = send(
        &router,
        manifest_request(Method::PUT, name, "other-team", update_id, Some(1)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["idempotency-replayed"], "false");
    assert_eq!(updated["stream_version"], 2);
    assert_eq!(
        ok_body(&router, "/v1/workloads/ledger").await,
        json!({"name":"ledger","owner":"other-team"})
    );

    // Reordering fields, quoting strings and choosing a new correlation ID preserves command identity.
    let fresh_router = test_router(&pool);
    let (status, headers, replayed) = send(&fresh_router, yaml(Method::POST, "/v1/workload-manifests", create_id,
        "spec: {environment: 'staging'}\nmetadata: {owner: ledger-team, name: ledger}\nkind: Workload\napiVersion: platform.fabric/v1\n")).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(headers["idempotency-replayed"], "true");
    assert_ne!(headers["x-correlation-id"], correlation.to_string());
    assert_eq!(replayed, original);
    let (_, headers, replayed) = send(
        &router,
        manifest_request(Method::PUT, name, "other-team", update_id, Some(1)),
    )
    .await;
    assert_eq!(headers["idempotency-replayed"], "true");
    assert_eq!(replayed, updated);

    for (request, expected_status, code) in [
        (
            manifest_request(Method::PUT, name, "third-team", Uuid::new_v4(), Some(1)),
            StatusCode::CONFLICT,
            "stale_stream_version",
        ),
        (
            manifest_request(Method::PUT, name, "other-team", update_id, Some(2)),
            StatusCode::CONFLICT,
            "command_id_conflict",
        ),
        (
            manifest_request(Method::POST, "other-stream", "ledger-team", create_id, None),
            StatusCode::CONFLICT,
            "command_id_conflict",
        ),
        (
            manifest_request(Method::PUT, name, "INVALID", Uuid::new_v4(), Some(2)),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_owner",
        ),
        (
            manifest_request(
                Method::PUT,
                "new-workload",
                "other-team",
                Uuid::new_v4(),
                Some(1),
            ),
            StatusCode::NOT_FOUND,
            "workload_not_found",
        ),
    ] {
        let (status, headers, body) = send(&router, request).await;
        assert_eq!(status, expected_status);
        assert_error(&headers, &body, code);
    }
    assert_eq!(ok_body(&router, manifest_path).await, updated);

    let first = ok_body(&router, &format!("{event_path}?limit=1")).await;
    assert_eq!(first["next_after_version"], 1);
    assert_eq!(
        first["events"][0]["correlation_id"],
        correlation.to_string()
    );
    assert_eq!(first["events"][0]["command_id"], create_id.to_string());
    assert_eq!(
        first["events"][0]["event_type"],
        "WorkloadManifestSubmitted"
    );
    assert!(first["events"][0]["timestamp_unix_ms"].as_i64().unwrap() > 0);
    let second = ok_body(&router, &format!("{event_path}?after_version=1&limit=1")).await;
    assert_eq!(second["next_after_version"], Value::Null);
    assert_eq!(second["events"][0]["stream_version"], 2);
    assert_eq!(second["events"][0]["event_type"], "WorkloadManifestUpdated");
    assert_eq!(
        ok_body(&router, &format!("{event_path}?after_version=2")).await,
        json!({"events": [], "next_after_version": null})
    );
    assert_eq!(counts(&pool).await, (2, 2, 1));
}

async fn counts(pool: &PgPool) -> (i64, i64, i64) {
    sqlx::query_as("SELECT (SELECT count(*) FROM workload_events), (SELECT count(*) FROM workload_command_receipts), (SELECT count(*) FROM workload_projection)")
        .fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn concurrent_commands_serialize_receipts_and_reject_stale_writes(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let commands = WorkloadCommands::new(database.clone());
    let queries = WorkloadQueries::new(database);
    let submitted = manifest("ledger-team", Environment::Development);
    let same = identity();
    let (left, right) = tokio::join!(
        commands.submit(submitted.clone(), same),
        commands.submit(submitted, same)
    );
    let (left, right) = (left.unwrap(), right.unwrap());
    assert_ne!(left.replayed, right.replayed);
    assert_eq!(left.record, right.record);

    let (first, second) = tokio::join!(
        commands.update(
            "ledger".into(),
            manifest("first-team", Environment::Staging),
            1,
            identity()
        ),
        commands.update(
            "ledger".into(),
            manifest("second-team", Environment::Production),
            1,
            identity()
        ),
    );
    let (winner, loser) = if first.is_ok() {
        (first, second)
    } else {
        (second, first)
    };
    let winner = winner.unwrap();
    assert!(matches!(loser, Err(CatalogError::StaleVersion)));
    let (projected, version) = queries.manifest("ledger".into()).await.unwrap();
    assert_eq!(version, 2);
    assert_eq!(&projected.workload.owner, winner.record.event.owner());
    assert_eq!(
        Some(projected.environment),
        winner.record.event.environment()
    );
    let history = queries
        .history("ledger".into(), EventPageRequest::new(0, 50).unwrap())
        .await
        .unwrap();
    assert_eq!(history.events, [left.record, winner.record]);
    assert_eq!(counts(&pool).await, (2, 2, 1));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn enforces_database_event_uniqueness_and_rolls_back_failed_projection(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let commands = WorkloadCommands::new(database.clone());
    let queries = WorkloadQueries::new(database);
    let record = commands
        .submit(
            manifest("ledger-team", Environment::Development),
            identity(),
        )
        .await
        .unwrap()
        .record;
    for (event_id, version, constraint) in [
        (record.event_id, 7, "workload_events_pkey"),
        (
            Uuid::new_v4(),
            1,
            "workload_events_stream_id_stream_version_key",
        ),
    ] {
        let mut tx = pool.begin().await.unwrap();
        let command_id = Uuid::new_v4();
        sqlx::query("INSERT INTO workload_command_receipts VALUES ($1, '{}'::jsonb, $2)")
            .bind(command_id)
            .bind(Uuid::new_v4())
            .execute(&mut *tx)
            .await
            .unwrap();
        let error = sqlx::query(
            "INSERT INTO workload_events (event_id, stream_id, stream_version, event_type, event_schema_version, command_id, correlation_id, payload)
             VALUES ($1, 'ledger', $2, 'WorkloadRegistered', 1, $3, $3, '{\"owner\":\"ledger-team\"}'::jsonb)",
        ).bind(event_id).bind(version).bind(command_id).execute(&mut *tx).await.unwrap_err();
        let database_error = error.as_database_error().unwrap();
        assert_eq!(database_error.constraint(), Some(constraint));
        tx.rollback().await.unwrap();
    }

    sqlx::query("ALTER TABLE workload_projection ADD CONSTRAINT fixture_owner CHECK (owner <> 'blocked-team')")
        .execute(&pool).await.unwrap();
    let command = identity();
    let blocked = manifest("blocked-team", Environment::Production);
    assert!(matches!(
        commands
            .update("ledger".into(), blocked.clone(), 1, command)
            .await,
        Err(CatalogError::Storage(_))
    ));
    assert_eq!(counts(&pool).await, (1, 1, 1));
    assert_eq!(
        queries.manifest("ledger".into()).await.unwrap(),
        (manifest("ledger-team", Environment::Development), 1)
    );
    sqlx::query("ALTER TABLE workload_projection DROP CONSTRAINT fixture_owner")
        .execute(&pool)
        .await
        .unwrap();
    let retried = commands
        .update("ledger".into(), blocked, 1, command)
        .await
        .unwrap();
    assert!(!retried.replayed);
    assert_eq!(retried.record.stream_version, 2);
    assert_eq!(counts(&pool).await, (2, 2, 1));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn replay_repairs_projection_deterministically_and_rolls_back_unknown_history(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let commands = WorkloadCommands::new(database.clone());
    commands
        .register("alpha".into(), "alpha-team".into(), Uuid::new_v4())
        .await
        .unwrap();
    commands
        .submit(
            manifest("ledger-team", Environment::Development),
            identity(),
        )
        .await
        .unwrap();
    commands
        .update(
            "ledger".into(),
            manifest("new-team", Environment::Staging),
            1,
            identity(),
        )
        .await
        .unwrap();
    let router = test_router(&pool);
    let manifest_path = "/v1/workloads/ledger/manifest";
    let history_path = "/v1/workloads/ledger/events";
    let expected = ok_body(&router, manifest_path).await;
    let history = ok_body(&router, history_path).await;
    sqlx::query("UPDATE workload_projection SET owner = 'wrong-team' WHERE name = 'ledger'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM workload_projection WHERE name = 'alpha'")
        .execute(&pool)
        .await
        .unwrap();
    for _ in 0..2 {
        assert_eq!(database.rebuild_projection().await.unwrap(), 2);
        assert_eq!(ok_body(&router, manifest_path).await, expected);
        assert_eq!(ok_body(&router, history_path).await, history);
        assert_eq!(
            ok_body(&router, "/v1/workloads/alpha").await["owner"],
            "alpha-team"
        );
    }

    for (kind, version) in [("FutureEvent", 1_i16), ("WorkloadManifestUpdated", 2_i16)] {
        sqlx::query("UPDATE workload_events SET event_type = $1, event_schema_version = $2 WHERE stream_id = 'ledger' AND stream_version = 2")
            .bind(kind).bind(version).execute(&pool).await.unwrap();
        assert!(matches!(
            database.rebuild_projection().await,
            Err(CatalogError::Storage(_))
        ));
        assert_eq!(ok_body(&router, manifest_path).await, expected);
        assert_eq!(
            ok_body(&router, "/v1/workloads/alpha").await["owner"],
            "alpha-team"
        );
    }
    sqlx::query("UPDATE workload_events SET event_type = 'WorkloadManifestUpdated', event_schema_version = 1 WHERE stream_id = 'ledger' AND stream_version = 2")
        .execute(&pool).await.unwrap();
    assert_eq!(database.rebuild_projection().await.unwrap(), 2);
    assert_eq!(ok_body(&router, history_path).await, history);
    assert_eq!(counts(&pool).await, (3, 3, 2));
}

async fn wait_for_event_table_lock(pool: &PgPool, mode: &str, granted: bool) {
    timeout(Duration::from_secs(5), async {
        loop {
            let found: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_locks WHERE relation = 'workload_events'::regclass AND mode = $1 AND granted = $2)")
                .bind(mode).bind(granted).fetch_one(pool).await.unwrap();
            if found {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("expected PostgreSQL lock was not observed");
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn replay_and_live_writes_wait_for_each_other_without_losing_updates(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let commands = WorkloadCommands::new(database.clone());
    commands
        .submit(
            manifest("ledger-team", Environment::Development),
            identity(),
        )
        .await
        .unwrap();
    for rebuild_first in [true, false] {
        let expected_version = if rebuild_first { 1 } else { 2 };
        let mut blocker = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE workload_projection IN SHARE MODE")
            .execute(&mut *blocker)
            .await
            .unwrap();
        let rebuild = || {
            tokio::spawn({
                let database = database.clone();
                async move { database.rebuild_projection().await.unwrap() }
            })
        };
        let write = || {
            tokio::spawn({
                let database = database.clone();
                async move {
                    WorkloadCommands::new(database)
                        .update(
                            "ledger".into(),
                            manifest("new-team", Environment::Staging),
                            expected_version,
                            identity(),
                        )
                        .await
                        .unwrap()
                }
            })
        };
        let (replay, update) = if rebuild_first {
            let replay = rebuild();
            wait_for_event_table_lock(&pool, "ShareRowExclusiveLock", true).await;
            let update = write();
            wait_for_event_table_lock(&pool, "RowExclusiveLock", false).await;
            (replay, update)
        } else {
            let update = write();
            wait_for_event_table_lock(&pool, "RowExclusiveLock", true).await;
            let replay = rebuild();
            wait_for_event_table_lock(&pool, "ShareRowExclusiveLock", false).await;
            (replay, update)
        };
        let before = ok_body(&test_router(&pool), "/v1/workloads/ledger/manifest").await;
        assert_eq!(before["stream_version"], expected_version);
        blocker.rollback().await.unwrap();
        let (rebuilt, updated) = timeout(Duration::from_secs(5), async {
            tokio::join!(replay, update)
        })
        .await
        .unwrap();
        assert_eq!(rebuilt.unwrap(), 1);
        assert_eq!(updated.unwrap().record.stream_version, expected_version + 1);
        let after = ok_body(&test_router(&pool), "/v1/workloads/ledger/manifest").await;
        assert_eq!(after["stream_version"], expected_version + 1);
    }
    assert_eq!(counts(&pool).await, (3, 3, 1));
}
