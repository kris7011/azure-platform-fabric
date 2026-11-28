use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode},
};
use serde_json::Value;
use tower::ServiceExt;
use uuid::Uuid;

pub async fn send(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = router.clone().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 64 * 1024).await.unwrap();
    (
        parts.status,
        parts.headers,
        serde_json::from_slice(&bytes).unwrap(),
    )
}

pub fn get(path: &str) -> Request<Body> {
    Request::get(path).body(Body::empty()).unwrap()
}

pub fn post(payload: impl Into<Body>) -> Request<Body> {
    Request::post("/v1/workloads")
        .header("content-type", "application/json")
        .body(payload.into())
        .unwrap()
}

pub fn yaml(method: Method, path: &str, command: Uuid, payload: impl Into<Body>) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/yaml")
        .header("x-command-id", command.to_string())
        .body(payload.into())
        .unwrap()
}

pub fn assert_error(headers: &HeaderMap, body: &Value, code: &str) {
    assert_eq!(body["error"]["code"], code);
    assert_eq!(
        body["error"]["correlation_id"],
        headers["x-correlation-id"].to_str().unwrap()
    );
}
