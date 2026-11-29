use std::time::Duration;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use jsonwebtoken::{Algorithm, get_current_timestamp};
use platform_api::{AuthMode, configured_app};
use platform_infrastructure::postgres::Postgres;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

#[path = "support/identity.rs"]
mod identity;
use identity::{READER, auth_config, bearer, claims, mode, signature};

fn router() -> Router {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://unused@127.0.0.1:1/unused")
        .unwrap();
    configured_app(Postgres::new(pool), Duration::from_millis(50), mode(), None)
}

// A successful authentication reaches operator policy. The test never opens PostgreSQL.
async fn rejected(router: &Router, bearer: Option<&str>, expected: StatusCode) {
    let mut request = Request::get("/v1/jobs/dead-letter")
        .header("x-correlation-id", "30000000-0000-4000-8000-000000000004")
        .header("x-role", "operator")
        .header("x-owner", "ledger-team")
        .header("x-tenant-id", identity::TENANT.to_string());
    if let Some(bearer) = bearer {
        request = request.header(header::AUTHORIZATION, bearer);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), expected);
    assert_eq!(
        response.headers()["x-correlation-id"],
        "30000000-0000-4000-8000-000000000004"
    );
    if expected == StatusCode::UNAUTHORIZED {
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
    }
}

#[tokio::test]
async fn valid_signature_reaches_policy_and_spoofed_headers_cannot_grant_operator() {
    let router = router();
    rejected(&router, Some(&bearer(READER)), StatusCode::FORBIDDEN).await;
    rejected(&router, None, StatusCode::UNAUTHORIZED).await;
    let token = bearer(READER);
    let request = Request::get("/v1/jobs/dead-letter")
        .header(header::AUTHORIZATION, &token)
        .header(header::AUTHORIZATION, &token)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.oneshot(request).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn rejects_untrusted_key_signatures_and_algorithms() {
    let router = router();
    let claims = claims(READER);
    for (kid, algorithm, trusted) in [
        ("fixture", Algorithm::RS256, false),
        ("untrusted", Algorithm::RS256, true),
        ("fixture", Algorithm::RS384, true),
        ("fixture", Algorithm::HS256, true),
    ] {
        let bearer = format!("Bearer {}", signature(&claims, kid, algorithm, trusted));
        rejected(&router, Some(&bearer), StatusCode::UNAUTHORIZED).await;
    }
}

#[tokio::test]
async fn validates_issuer_audience_tenant_lifetime_client_and_scope() {
    let router = router();
    let now = get_current_timestamp();
    for (claim, invalid) in [
        ("aud", json!(Uuid::new_v4())),
        ("iss", json!("https://untrusted.example/v2.0")),
        ("tid", json!(Uuid::new_v4())),
        ("oid", json!(Uuid::new_v4())),
        ("exp", json!(now - 1)),
        ("nbf", json!(now + 30)),
        ("azp", json!(Uuid::new_v4())),
        ("scp", json!("Another.Access")),
        ("ver", json!("1.0")),
    ] {
        let mut claims = claims(READER);
        claims[claim] = invalid;
        let bearer = format!(
            "Bearer {}",
            signature(&claims, "fixture", Algorithm::RS256, true)
        );
        rejected(&router, Some(&bearer), StatusCode::UNAUTHORIZED).await;
    }
    let mut claims = claims(READER);
    claims.as_object_mut().unwrap().remove("nbf");
    let bearer = format!(
        "Bearer {}",
        signature(&claims, "fixture", Algorithm::RS256, true)
    );
    rejected(&router, Some(&bearer), StatusCode::UNAUTHORIZED).await;
}

#[tokio::test]
async fn application_token_requires_signed_role_and_matching_server_permission() {
    let router = router();
    let mut claims = claims(READER);
    claims.as_object_mut().unwrap().remove("scp");
    claims["idtyp"] = json!("app");
    let make_token = |claims: &Value| {
        format!(
            "Bearer {}",
            signature(claims, "fixture", Algorithm::RS256, true)
        )
    };
    for roles in [json!([]), json!(["Fabric.Platform.Operate"])] {
        claims["roles"] = roles;
        rejected(
            &router,
            Some(&make_token(&claims)),
            StatusCode::UNAUTHORIZED,
        )
        .await;
    }
    claims["roles"] = json!(["Fabric.Workloads.Read", "Fabric.Platform.Operate"]);
    rejected(&router, Some(&make_token(&claims)), StatusCode::FORBIDDEN).await;
}

#[test]
fn incomplete_or_invalid_auth_configuration_fails_closed() {
    for (field, invalid) in [
        ("tenant_id", json!(Uuid::nil())),
        ("audience", json!("bad")),
        ("keys", json!([])),
        ("principals", json!([])),
        ("allowed_clients", json!([])),
    ] {
        let mut configuration = auth_config();
        configuration[field] = invalid;
        assert!(
            AuthMode::entra(&serde_json::to_vec(&configuration).unwrap()).is_err(),
            "{field}"
        );
    }
    let mut configuration = auth_config();
    configuration["keys"][0]["n"] = Value::String("bad".into());
    assert!(AuthMode::entra(&serde_json::to_vec(&configuration).unwrap()).is_err());
    let mut configuration = auth_config();
    let duplicate = configuration["keys"][0].clone();
    configuration["keys"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert!(AuthMode::entra(&serde_json::to_vec(&configuration).unwrap()).is_err());
}
