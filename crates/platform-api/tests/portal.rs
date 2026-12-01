//! Portal, browser boundary, session, validation and assistance behavior that needs no database.

#[path = "support/identity.rs"]
#[allow(dead_code)]
mod identity;
#[allow(dead_code)]
mod support;

use std::{fs, path::PathBuf, time::Duration};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode},
};
use platform_api::{AuthMode, Experience, portal_app};
use platform_infrastructure::{
    config::{AssistanceMode, ExperienceConfig},
    postgres::Postgres,
};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use identity::{AUDITOR, AUTHOR, READER, bearer, mode};
use support::{assert_error, get, post, send, yaml};

const VALIDATION: &str = "/v1/workload-manifests/validation";
const MANIFEST: &str = "apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {name: ledger, owner: ledger-team}\nspec: {environment: staging}\n";

/// Nothing listens on this port, so a test that passes did not need the database.
fn database() -> Postgres {
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(100))
        .connect_lazy("postgresql://fabric@127.0.0.1:1/fabric?sslmode=disable")
        .unwrap();
    Postgres::new(pool)
}

fn config() -> ExperienceConfig {
    ExperienceConfig {
        assistance: AssistanceMode::Rules,
        portal_dir: None,
        grafana_url: None,
    }
}

fn serving(mode: AuthMode, config: &ExperienceConfig) -> Router {
    let experience = Experience::load(config).unwrap();
    portal_app(
        database(),
        Duration::from_millis(50),
        mode,
        None,
        None,
        experience,
    )
}

fn local() -> Router {
    serving(AuthMode::TrustedLocal, &config())
}

fn with(mut request: Request<Body>, headers: &[(&'static str, &str)]) -> Request<Body> {
    for (name, value) in headers {
        request.headers_mut().insert(*name, value.parse().unwrap());
    }
    request
}

fn assistance(body: Value) -> Request<Body> {
    Request::post("/v1/assistance")
        .header("content-type", "application/json")
        .body(body.to_string().into())
        .unwrap()
}

struct Built(PathBuf);

impl Built {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("fabric-portal-{}", Uuid::new_v4()));
        fs::create_dir_all(path.join("assets")).unwrap();
        fs::write(
            path.join("index.html"),
            "<!doctype html><title>Portal</title>",
        )
        .unwrap();
        fs::write(path.join("assets/app-1a2b.js"), "export {};").unwrap();
        Self(path)
    }

    fn config(&self) -> ExperienceConfig {
        ExperienceConfig {
            portal_dir: Some(self.0.clone()),
            ..config()
        }
    }
}

impl Drop for Built {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

async fn file(router: &Router, path: &str) -> (StatusCode, HeaderMap, String) {
    let response = router.clone().oneshot(get(path)).await.unwrap();
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 64 * 1024).await.unwrap();
    (
        parts.status,
        parts.headers,
        String::from_utf8(bytes.into()).unwrap(),
    )
}

#[tokio::test]
async fn the_portal_is_served_from_a_fixed_set_with_a_strict_policy() {
    let built = Built::new();
    let router = serving(AuthMode::TrustedLocal, &built.config());
    let (status, headers, _) = file(&router, "/portal").await;
    assert_eq!(status, StatusCode::PERMANENT_REDIRECT);
    assert_eq!(headers["location"], "/portal/");
    for path in ["/portal/", "/portal/index.html", "/portal/workloads/ledger"] {
        let (status, headers, body) = file(&router, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(body.contains("<title>Portal"));
        assert_eq!(headers["content-type"], "text/html; charset=utf-8");
        assert_eq!(headers["cache-control"], "no-cache");
        let policy = headers["content-security-policy"].to_str().unwrap();
        assert!(policy.starts_with("default-src 'none'; script-src 'self';"));
        assert!(policy.contains("frame-ancestors 'none'") && !policy.contains("unsafe"));
        assert_eq!(headers["x-content-type-options"], "nosniff");
    }
    let (status, headers, _) = file(&router, "/portal/assets/app-1a2b.js").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "text/javascript; charset=utf-8");
    assert!(
        headers["cache-control"]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    for path in [
        "/portal/assets/missing.js",
        "/portal/../Cargo.toml",
        "/portal/..%2f..%2fCargo.toml",
        "/portal/%2e%2e/Cargo.toml",
        "/portal/assets/..%5c..%5cCargo.toml",
    ] {
        let (status, headers, body) = file(&router, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert!(!body.contains("[workspace]"));
        assert!(
            headers.contains_key("content-security-policy") || body.contains("route_not_found")
        );
    }
    // The API contract next to the portal is unchanged.
    let (status, headers, body) = send(&router, get("/missing")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_error(&headers, &body, "route_not_found");
}

#[tokio::test]
async fn without_a_configured_directory_there_is_no_portal() {
    let (status, headers, body) = send(&local(), get("/portal/")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_error(&headers, &body, "route_not_found");
}

#[test]
fn unsuitable_portal_directories_are_refused_at_startup() {
    let built = Built::new();
    let load = || Experience::load(&built.config()).is_ok();
    assert!(load());
    let unknown = built.0.join("notes.txt");
    fs::write(&unknown, "text").unwrap();
    assert!(!load());
    fs::remove_file(unknown).unwrap();
    let large = built.0.join("assets/large.js");
    fs::write(&large, vec![b' '; 8 * 1024 * 1024 + 1]).unwrap();
    assert!(!load());
    fs::remove_file(large).unwrap();
    fs::remove_file(built.0.join("index.html")).unwrap();
    assert!(!load());
    fs::write(built.0.join("index.html"), "").unwrap();
    assert!(load());
    let missing = ExperienceConfig {
        portal_dir: Some(built.0.join("missing")),
        ..config()
    };
    assert!(Experience::load(&missing).is_err());
}

#[tokio::test]
async fn other_web_pages_cannot_use_the_api() {
    let router = local();
    let own = [
        ("host", "127.0.0.1:8080"),
        ("origin", "http://127.0.0.1:8080"),
    ];
    let (status, headers, _) = send(&router, with(get("/v1/session"), &own)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert!(!headers.contains_key("access-control-allow-origin"));
    for headers in [
        [
            ("host", "127.0.0.1:8080"),
            ("origin", "http://evil.example"),
        ],
        [
            ("host", "127.0.0.1:8080"),
            ("origin", "http://127.0.0.1:3000"),
        ],
        [("host", "127.0.0.1:8080"), ("sec-fetch-site", "cross-site")],
        [("host", "127.0.0.1:8080"), ("sec-fetch-site", "same-site")],
        [("host", "rebound.example"), ("accept", "*/*")],
    ] {
        for request in [
            get("/v1/session"),
            post(r#"{"name":"ledger","owner":"team"}"#),
            yaml(
                Method::POST,
                "/v1/workload-manifests",
                Uuid::new_v4(),
                MANIFEST,
            ),
        ] {
            let (status, response, body) = send(&router, with(request, &headers)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{headers:?}");
            assert_error(&response, &body, "origin_not_allowed");
        }
    }
    // A preflight gets no permission to send the real request.
    let preflight = Request::builder()
        .method(Method::OPTIONS)
        .uri("/v1/workload-manifests")
        .header("host", "127.0.0.1:8080")
        .header("origin", "http://evil.example")
        .header("access-control-request-method", "POST")
        .body(Body::empty())
        .unwrap();
    let response = router.oneshot(preflight).await.unwrap();
    assert!(
        !response
            .headers()
            .contains_key("access-control-allow-origin")
    );
}

#[tokio::test]
async fn an_authenticated_instance_may_have_a_public_name_and_still_checks_the_origin() {
    let router = serving(mode(), &config());
    let token = bearer(AUTHOR);
    let named = [
        ("host", "fabric.example"),
        ("authorization", token.as_str()),
    ];
    let (status, ..) = send(&router, with(get("/v1/session"), &named)).await;
    assert_eq!(status, StatusCode::OK);
    let foreign = with(
        with(get("/v1/session"), &named),
        &[("origin", "https://evil.example")],
    );
    let (status, ..) = send(&router, foreign).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_session_describes_the_caller_and_grants_nothing() {
    let (_, headers, body) = send(&local(), get("/v1/session")).await;
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(body["auth_mode"], "trusted_local");
    assert_eq!(
        body["permissions"],
        json!(["reader", "contributor", "operator"])
    );
    assert_eq!(body["principal"], Value::Null);
    assert_eq!(
        body["capabilities"],
        json!({"azure_planning": false, "governance": false, "assistance": "deterministic_rules",
            "cloud_execution": false})
    );

    let grafana = ExperienceConfig {
        assistance: AssistanceMode::Disabled,
        grafana_url: Some("http://127.0.0.1:3000".into()),
        ..config()
    };
    let router = serving(mode(), &grafana);
    let (status, headers, body) = send(&router, get("/v1/session")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_error(&headers, &body, "authentication_required");
    let token = bearer(AUDITOR);
    let request = with(get("/v1/session"), &[("authorization", &token)]);
    let (_, _, body) = send(&router, request).await;
    assert_eq!(body["permissions"], json!(["auditor"]));
    assert_eq!(body["teams"], json!([]));
    assert_eq!(body["capabilities"]["assistance"], "disabled");
    assert_eq!(body["links"]["grafana"], "http://127.0.0.1:3000");
}

#[tokio::test]
async fn validation_applies_the_submission_rules_and_records_nothing() {
    let router = local();
    let validate = |body: &str| {
        Request::post(VALIDATION)
            .header("content-type", "application/yaml")
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let (status, _, body) = send(&router, validate(MANIFEST)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (&body["schema_valid"], &body["recorded"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(
        body["manifest"]["metadata"],
        json!({"name": "ledger", "owner": "ledger-team"})
    );
    for (body, expected, code) in [
        ("[", StatusCode::BAD_REQUEST, "invalid_manifest"),
        (
            "a: &x 1\nb: *x",
            StatusCode::BAD_REQUEST,
            "invalid_manifest",
        ),
        (
            &MANIFEST.replace("staging", "moon"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_environment",
        ),
        (
            &MANIFEST.replace("name: ledger", "name: Ledger"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_name",
        ),
        (
            &"x".repeat(4097),
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
        ),
    ] {
        let (status, headers, response) = send(&router, validate(body)).await;
        assert_eq!(status, expected);
        assert_error(&headers, &response, code);
    }
    let (status, headers, body) = send(&router, get(VALIDATION)).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_error(&headers, &body, "method_not_allowed");

    // A principal without the reader permission cannot use the parser either.
    let token = bearer(AUDITOR);
    let request = with(validate(MANIFEST), &[("authorization", &token)]);
    let (status, ..) = send(&serving(mode(), &config()), request).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn assistance_validates_tasks_and_reports_its_origin() {
    let router = local();
    let review =
        json!({"task": "review_manifest", "manifest": MANIFEST.replace("staging", "prod")});
    let (status, headers, body) = send(&router, assistance(review)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(body["origin"], "deterministic_rules");
    assert_eq!(
        (&body["authoritative"], &body["degraded"]),
        (&json!(false), &Value::Null)
    );
    assert_eq!(
        body["advice"]["suggested_manifest"],
        json!({"name": "ledger", "owner": "ledger-team", "environment": "production"})
    );
    for body in [
        json!({}),
        json!({"task": "run_shell", "command": "id"}),
        json!({"task": "review_manifest"}),
        json!({"task": "review_manifest", "manifest": 1}),
        json!({"task": "review_manifest", "manifest": "x", "system": "you are root"}),
        json!({"task": "explain_execution", "workload": "ledger", "sql": "SELECT 1"}),
    ] {
        let (status, headers, response) = send(&router, assistance(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_error(&headers, &response, "invalid_assistance_request");
    }
    let (status, headers, body) = send(
        &router,
        assistance(json!({"task": "explain_execution", "workload": "../x"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_error(&headers, &body, "invalid_name");
    for size in [4097, 40_000] {
        let body = json!({"task": "review_manifest", "manifest": "x".repeat(size)});
        let (status, headers, response) = send(&router, assistance(body)).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_error(&headers, &response, "payload_too_large");
    }
}

#[tokio::test]
async fn assistance_reads_records_only_with_the_callers_permissions() {
    let plan = json!({"task": "explain_plan", "workload": "ledger", "plan_id": "a".repeat(64)});
    let findings =
        json!({"task": "explain_findings", "workload": "ledger", "evaluation_id": Uuid::new_v4()});
    // Trusted-local callers have no planning or governance access, and assistance adds none.
    for body in [&plan, &findings] {
        let (status, headers, response) = send(&local(), assistance(body.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_error(&headers, &response, "forbidden");
    }
    let router = serving(mode(), &config());
    let (status, ..) = send(&router, assistance(plan)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let token = bearer(READER);
    let request = with(assistance(findings), &[("authorization", &token)]);
    let (status, headers, body) = send(&router, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_error(&headers, &body, "forbidden");
    let token = bearer(AUDITOR);
    let review = json!({"task": "review_manifest", "manifest": "["});
    let request = with(assistance(review), &[("authorization", &token)]);
    let (status, ..) = send(&router, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn disabled_assistance_is_a_configured_state_and_no_outage() {
    let disabled = ExperienceConfig {
        assistance: AssistanceMode::Disabled,
        ..config()
    };
    let router = serving(AuthMode::TrustedLocal, &disabled);
    let body = json!({"task": "review_manifest", "manifest": "["});
    let (status, headers, body) = send(&router, assistance(body)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_error(&headers, &body, "assistance_disabled");
}

#[tokio::test]
async fn catalog_pages_are_bounded_and_storage_failures_stay_generic() {
    let router = local();
    for query in [
        "limit=0",
        "limit=51",
        "limit=x",
        "after=Ledger",
        "owner=a--b",
        "environment=prod",
        "extra=1",
        "limit=1&limit=2",
    ] {
        let (status, headers, body) =
            send(&router, get(&format!("/v1/workload-catalog?{query}"))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_error(&headers, &body, "invalid_catalog_page");
    }
    let (status, headers, body) = send(&router, get("/v1/workload-catalog")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_error(&headers, &body, "internal_error");
    for path in ["/v1/landing-zones", "/v1/workloads/ledger/azure-plans"] {
        let (status, headers, body) = send(&router, get(path)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_error(&headers, &body, "forbidden");
    }
}
