mod support;

use std::time::Duration;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use platform_infrastructure::postgres::Postgres;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

use support::{assert_error, get, post, send};

async fn router_without_database() -> Router {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgresql://fabric@127.0.0.1/fabric")
        .unwrap();
    pool.close().await;
    platform_api::app(Postgres::new(pool), Duration::from_millis(100))
}

#[tokio::test]
async fn liveness_has_no_database_dependency_but_readiness_does() {
    let router = router_without_database().await;

    let (status, headers, body) = send(&router, get("/health/live")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "status": "live" }));
    assert_eq!(headers["cache-control"], "no-store");

    let (status, headers, body) = send(&router, get("/health/ready")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_error(&headers, &body, "not_ready");
}

#[tokio::test]
async fn correlation_accepts_a_uuid_and_replaces_malformed_or_duplicate_headers() {
    let router = router_without_database().await;
    let id = Uuid::new_v4();
    let mut request = get("/missing");
    request
        .headers_mut()
        .insert("x-correlation-id", id.to_string().parse().unwrap());
    let (status, headers, body) = send(&router, request).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(headers["x-correlation-id"], id.to_string().as_str());
    assert_error(&headers, &body, "route_not_found");

    for values in [
        vec![],
        vec!["caller text".to_owned()],
        vec![id.to_string(), id.to_string()],
    ] {
        let mut request = get("/health/live");
        for value in values {
            request
                .headers_mut()
                .append("x-correlation-id", value.parse().unwrap());
        }
        let (_, headers, _) = send(&router, request).await;
        let generated = Uuid::parse_str(headers["x-correlation-id"].to_str().unwrap()).unwrap();
        assert_ne!(generated, id);
        assert_eq!(generated.get_version_num(), 4);
    }
}

#[tokio::test]
async fn rejects_invalid_inputs_and_http_methods_with_consistent_errors() {
    let router = router_without_database().await;

    for (request, expected_status, code) in [
        (
            post(r#"{"name":"UPPER","owner":"platform"}"#),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_name",
        ),
        (
            post(r#"{"name":"workload","owner":"no--thanks"}"#),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_owner",
        ),
        (post("{"), StatusCode::BAD_REQUEST, "invalid_json"),
        (
            post(r#"{"name":"workload","owner":"team","unknown":true}"#),
            StatusCode::BAD_REQUEST,
            "invalid_json",
        ),
        (
            Request::post("/v1/workloads").body(Body::empty()).unwrap(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
        ),
        (
            post("x".repeat(4097)),
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
        ),
        (
            get("/v1/workloads/invalid%2Fname"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_name",
        ),
        (
            get("/v1/workloads"),
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
        ),
    ] {
        let (status, headers, body) = send(&router, request).await;
        assert_eq!(status, expected_status);
        assert_error(&headers, &body, code);
        if status == StatusCode::METHOD_NOT_ALLOWED {
            assert_eq!(headers["allow"], "POST");
        }
    }
}

#[tokio::test]
async fn hides_storage_failure_details_in_http_errors() {
    let router = router_without_database().await;
    let (status, headers, body) =
        send(&router, post(r#"{"name":"example","owner":"test-team"}"#)).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_error(&headers, &body, "internal_error");
    assert_eq!(body["error"]["message"], "An internal operation failed.");
}
