mod support;

use std::time::Duration;

use axum::http::StatusCode;
use platform_infrastructure::postgres::{MIGRATOR, Postgres};
use serde_json::json;
use sqlx::PgPool;

use support::{assert_error, get, post, send};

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
