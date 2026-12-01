//! Telemetry behavior that needs no database.

#[path = "support/identity.rs"]
#[allow(dead_code)]
mod identity;
#[path = "support/telemetry.rs"]
mod probe;
#[allow(dead_code)]
mod support;

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use opentelemetry::{
    Context,
    trace::{
        Span, SpanContext, SpanId, SpanKind, Status, TraceContextExt, TraceFlags, TraceId,
        TraceState, Tracer, TracerProvider,
    },
};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use platform_infrastructure::{
    postgres::Postgres,
    telemetry::{
        TRACE_TARGET,
        metrics::{HttpOutcome, LATENCY_THRESHOLD, StateFeed},
        sampler, trace_layer,
    },
};
use sqlx::postgres::PgPoolOptions;
use tokio::time::timeout;
use tracing_subscriber::layer::SubscriberExt;
use uuid::Uuid;

use identity::{AUTHOR, bearer, mode};
use probe::{Probe, assert_in_inventory, attribute, named, record_spans, spans_of};
use support::{get, post, send, yaml};

const DURATION: &str = "http.server.request.duration";
const SLI: &str = "fabric.api.sli.requests";

/// Nothing listens on this port, so every storage operation fails.
async fn unavailable(probe: &Probe) -> Postgres {
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(100))
        .connect_lazy("postgresql://fabric@127.0.0.1:1/fabric?sslmode=disable")
        .unwrap();
    Postgres::new(pool).with_metrics(&probe.metrics)
}

async fn router(probe: &Probe) -> Router {
    platform_api::app(unavailable(probe).await, Duration::from_millis(300))
}

fn trace_request(traceparent: &str) -> Request<Body> {
    let mut request = get("/health/live");
    request
        .headers_mut()
        .insert("traceparent", traceparent.parse().unwrap());
    request
}

fn new_trace() -> String {
    Uuid::new_v4().simple().to_string()
}

#[tokio::test]
async fn each_exchange_is_counted_once_under_its_route_template() {
    let probe = Probe::new();
    let app = router(&probe).await;
    let route = "/v1/workloads/{name}/execution";
    for index in 0..20 {
        let path = format!("/v1/workloads/private-name-{index}/execution");
        assert_eq!(
            send(&app, get(&path)).await.0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            send(&app, get(&format!("/unknown/{index}"))).await.0,
            StatusCode::NOT_FOUND
        );
        let method = Method::from_bytes(format!("CUSTOM{index}").as_bytes()).unwrap();
        let request = Request::builder()
            .method(method)
            .uri("/v1/workloads")
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(&app, request).await.0, StatusCode::METHOD_NOT_ALLOWED);
    }
    let failed = [("http.route", route), ("outcome", "server_error")];
    assert_eq!(probe.value(DURATION, &failed), Some(20.0));
    let unmatched = [("http.route", "<unmatched>"), ("outcome", "client_error")];
    assert_eq!(probe.value(DURATION, &unmatched), Some(20.0));
    let custom = [("http.route", "/v1/workloads"), ("outcome", "client_error")];
    assert_eq!(probe.value(DURATION, &custom), Some(20.0));
    assert_eq!(probe.value(DURATION, &[]), Some(60.0));
    assert_eq!(probe.value("http.server.active_requests", &[]), Some(0.0));
    // Sixty distinct exchanges produced three series, and the SLI counted only eligible ones.
    let series = probe.series();
    let durations = series.iter().filter(|series| series.name == DURATION);
    assert_eq!(durations.count(), 3);
    assert_eq!(probe.value(SLI, &[]), Some(20.0));
    assert_eq!(
        probe.value(SLI, &[("result", "bad"), ("latency", "any")]),
        Some(20.0)
    );
}

#[tokio::test]
async fn client_failures_and_disabled_features_are_not_service_failures() {
    let probe = Probe::new();
    let app = platform_api::configured_app(
        unavailable(&probe).await,
        Duration::from_millis(300),
        mode(),
        None,
    );
    let plans = "/v1/workloads/ledger/azure-plans";
    assert_eq!(
        send(&app, get("/v1/workloads/ledger")).await.0,
        StatusCode::UNAUTHORIZED
    );
    let authorized = |mut request: Request<Body>| {
        request
            .headers_mut()
            .insert("authorization", bearer(AUTHOR).parse().unwrap());
        request
    };
    let disabled = Request::post(plans)
        .header("content-type", "application/json")
        .body(Body::from(r#"{"stream_version":1}"#))
        .unwrap();
    let (status, _, body) = send(&app, authorized(disabled)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "azure_planning_disabled");
    let invalid = authorized(get("/v1/workloads/INVALID"));
    assert_eq!(
        send(&app, invalid).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for (outcome, expected) in [
        ("unauthenticated", 1.0),
        ("disabled", 1.0),
        ("client_error", 1.0),
        ("server_error", 0.0),
    ] {
        assert_eq!(
            probe.count(DURATION, &[("outcome", outcome)]),
            expected,
            "{outcome}"
        );
    }
    assert_eq!(probe.value(SLI, &[]), None);

    // A storage failure on the same route is a service failure.
    let failed = authorized(get("/v1/workloads/ledger"));
    assert_eq!(
        send(&app, failed).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(probe.value(SLI, &[("result", "bad")]), Some(1.0));
}

#[tokio::test]
async fn health_routes_report_dependencies_without_entering_the_indicators() {
    let probe = Probe::new();
    let app = router(&probe).await;
    assert_eq!(send(&app, get("/health/live")).await.0, StatusCode::OK);
    assert_eq!(
        send(&app, get("/health/ready")).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        probe.value("fabric.api.readiness.checks", &[("outcome", "unavailable")]),
        Some(1.0)
    );
    let ping = [("operation", "ping"), ("outcome", "error")];
    assert_eq!(
        probe.value("fabric.db.operation.duration", &ping),
        Some(1.0)
    );
    let ready = [("http.route", "/health/ready"), ("outcome", "server_error")];
    assert_eq!(probe.value(DURATION, &ready), Some(1.0));
    assert_eq!(probe.value(SLI, &[]), None);
}

#[tokio::test]
async fn cancellations_panics_and_the_latency_threshold_are_classified() {
    let probe = Probe::new();
    let begin = || probe.metrics.begin_request("/v1/workloads/{name}");
    // A caller that leaves quickly is excluded. One that leaves late saw a failure.
    drop(begin());
    assert_eq!(probe.value(SLI, &[]), None);
    let slow = begin();
    tokio::time::sleep(LATENCY_THRESHOLD + Duration::from_millis(20)).await;
    drop(slow);
    assert_eq!(probe.value(SLI, &[("result", "bad")]), Some(1.0));
    assert_eq!(
        probe.value(DURATION, &[("outcome", "cancelled")]),
        Some(2.0)
    );

    let guard = begin();
    let task = tokio::spawn(async move {
        let _guard = guard;
        panic!("expected by this test");
    });
    assert!(task.await.unwrap_err().is_panic());
    assert_eq!(
        probe.value(DURATION, &[("outcome", "server_error")]),
        Some(1.0)
    );
    assert_eq!(probe.value(SLI, &[("result", "bad")]), Some(2.0));

    begin().finish(HttpOutcome::Success);
    let late = begin();
    tokio::time::sleep(LATENCY_THRESHOLD + Duration::from_millis(20)).await;
    late.finish(HttpOutcome::Success);
    assert_eq!(probe.value(SLI, &[("latency", "within")]), Some(1.0));
    assert_eq!(probe.value(SLI, &[("latency", "beyond")]), Some(1.0));
    let durations: Vec<_> = probe
        .series()
        .into_iter()
        .filter(|series| series.name == DURATION && series.labels["outcome"] == "success")
        .collect();
    assert_eq!((durations.len(), durations[0].value), (1, 2.0));
    assert!(durations[0].sum >= LATENCY_THRESHOLD.as_secs_f64());
    assert_eq!(probe.value("http.server.active_requests", &[]), Some(0.0));
}

#[tokio::test]
async fn counters_start_at_zero_and_match_the_reviewed_inventory() {
    let probe = Probe::new();
    probe.metrics.initialize_api();
    probe.metrics.initialize_worker();
    probe.metrics.observe_process("api");
    probe.metrics.worker_poll(None);
    let app = router(&probe).await;
    send(&app, get("/v1/workloads/ledger")).await;
    send(&app, get("/health/ready")).await;
    let request = yaml(
        Method::POST,
        "/v1/workload-manifests",
        Uuid::new_v4(),
        "apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {name: private-name, owner: private-team}\nspec: {environment: staging}\n",
    );
    assert_eq!(
        send(&app, request).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let failed = [("command", "submit"), ("outcome", "failed")];
    assert_eq!(probe.value("fabric.commands", &failed), Some(1.0));
    // A command that storage refused appended nothing.
    assert_eq!(probe.count("fabric.events.appended", &[]), 0.0);
    assert_eq!(
        probe.value(SLI, &[("result", "good"), ("latency", "within")]),
        Some(0.0)
    );
    assert_eq!(
        probe.value("fabric.execution.completed", &[("outcome", "succeeded")]),
        Some(0.0)
    );
    let series = probe.series();
    assert_in_inventory(&series);
    let exported = format!("{series:?}");
    assert!(!exported.contains("private"));
}

#[tokio::test]
async fn labels_and_spans_exclude_identities_credentials_and_bodies() {
    record_spans();
    let probe = Probe::new();
    let app = platform_api::configured_app(
        unavailable(&probe).await,
        Duration::from_millis(300),
        mode(),
        None,
    );
    let (trace, token, correlation) = (new_trace(), bearer(AUTHOR), Uuid::new_v4());
    let mut request = post(r#"{"name":"private-name","owner":"ledger-team"}"#);
    for (name, value) in [
        ("traceparent", format!("00-{trace}-00f067aa0ba902b7-01")),
        ("tracestate", "vendor=private-state".to_owned()),
        ("baggage", "tenant=private-baggage".to_owned()),
        ("authorization", token.clone()),
        ("x-correlation-id", correlation.to_string()),
        ("user-agent", "private-agent".to_owned()),
    ] {
        request.headers_mut().insert(name, value.parse().unwrap());
    }
    send(&app, request).await;
    let spans = spans_of(&trace);
    let server = named(&spans, "POST /v1/workloads");
    assert_eq!(server.span_kind, SpanKind::Server);
    assert_eq!(server.status, Status::error(""));
    named(&spans, "command.execute");
    let mut keys = BTreeSet::new();
    for span in &spans {
        assert!(span.span_context.trace_state().header().is_empty());
        assert!(span.events.is_empty(), "log events are not exported");
        keys.extend(span.attributes.iter().map(|pair| pair.key.to_string()));
    }
    let expected = [
        "busy_ns",
        "command",
        "correlation_id",
        "idle_ns",
        "method",
        "route",
    ];
    for key in &keys {
        assert!(
            expected.contains(&key.as_str()),
            "unexpected attribute {key}"
        );
    }
    let exported = format!("{spans:?}{:?}", probe.series());
    let secret = token.rsplit('.').next().unwrap();
    for private in ["private", "ledger-team", secret, &AUTHOR.to_string()] {
        assert!(!exported.contains(private), "{private}");
    }
    // Correlation stays a span attribute and never becomes a metric label or the trace ID.
    assert_eq!(
        attribute(server, "correlation_id"),
        Some(correlation.to_string())
    );
    assert!(!format!("{:?}", probe.series()).contains(&correlation.to_string()));
    assert_ne!(correlation.simple().to_string(), trace);
}

#[tokio::test]
async fn only_one_valid_bounded_traceparent_is_continued() {
    record_spans();
    let probe = Probe::new();
    let app = router(&probe).await;
    let trace = new_trace();
    let valid = format!("00-{trace}-00f067aa0ba902b7-01");
    let (status, headers, _) = send(&app, trace_request(&valid)).await;
    assert_eq!(status, StatusCode::OK);
    // The correlation contract is unchanged and no trace header is returned.
    assert!(Uuid::parse_str(headers["x-correlation-id"].to_str().unwrap()).is_ok());
    assert!(headers.get("traceparent").is_none());
    let spans = spans_of(&trace);
    let server = named(&spans, "GET /health/live");
    assert_eq!(
        server.parent_span_id,
        SpanId::from_hex("00f067aa0ba902b7").unwrap()
    );
    assert!(server.parent_span_is_remote);

    for invalid in [
        valid.to_uppercase(),
        valid.replace("00-", "ff-"),
        format!("{valid}-{}", "a".repeat(8 * 1024)),
        format!("{valid}, {valid}"),
        valid.replace("00f067aa0ba902b7", "0000000000000000"),
    ] {
        let (status, _, _) = send(&app, trace_request(&invalid)).await;
        assert_eq!(status, StatusCode::OK);
    }
    let mut repeated = trace_request(&valid);
    repeated
        .headers_mut()
        .append("traceparent", valid.parse().unwrap());
    send(&app, repeated).await;
    assert_eq!(spans_of(&trace).len(), 1);
}

#[test]
fn a_caller_cannot_force_or_prevent_sampling() {
    for (ratio, flags, expected) in [
        (0.0, TraceFlags::SAMPLED, 0),
        (1.0, TraceFlags::default(), 1),
    ] {
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_sampler(sampler(ratio))
            .with_simple_exporter(exporter.clone())
            .build();
        let caller = SpanContext::new(
            TraceId::from(7),
            SpanId::from(7),
            flags,
            true,
            TraceState::default(),
        );
        let parent = Context::new().with_remote_span_context(caller);
        provider
            .tracer("test")
            .start_with_context("request", &parent)
            .end();
        assert_eq!(exporter.get_finished_spans().unwrap().len(), expected);
    }
}

#[test]
fn only_platform_spans_are_exported_and_events_never() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let layer = trace_layer(provider.tracer("test"));
    tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), || {
        tracing::info_span!(target: TRACE_TARGET, "platform").in_scope(|| {
            tracing::info!(target: TRACE_TARGET, "belongs to the JSON log");
            // Dependencies choose their own names and attributes, such as statements and addresses.
            tracing::info_span!(target: "sqlx::query", "dependency", db.statement = "private")
                .in_scope(|| {});
            tracing::info_span!(target: "hyper::proto", "dependency", peer = "private")
                .in_scope(|| {});
            tracing::info_span!(target: "platform", "similar name").in_scope(|| {});
        });
        tracing::info_span!(target: "platform_worker", "crate").in_scope(|| {});
    });
    let spans = exporter.get_finished_spans().unwrap();
    let names: Vec<_> = spans.iter().map(|span| span.name.as_ref()).collect();
    assert_eq!(names, ["platform", "crate"]);
    assert!(spans.iter().all(|span| span.events.is_empty()));
}

#[tokio::test]
async fn state_sampling_is_sequential_bounded_and_reports_an_unavailable_database() {
    let probe = Probe::new();
    let database = unavailable(&probe).await;
    let feed = StateFeed::default();
    probe.metrics.observe_state(&feed, Duration::from_secs(60));
    assert_eq!(probe.value("fabric.database.available", &[]), None);
    let start = Instant::now();
    let sampling = database.sample_periodically(Duration::from_millis(20), feed.clone());
    assert!(
        timeout(Duration::from_millis(700), sampling).await.is_err(),
        "sampling ends only when it is cancelled"
    );
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(probe.value("fabric.database.available", &[]), Some(0.0));
    let samples = [("operation", "state_sample"), ("outcome", "error")];
    let count = probe.count("fabric.db.operation.duration", &samples);
    // Each attempt waits for the 100 ms acquire timeout, so samples cannot pile up.
    assert!((1.0..=7.0).contains(&count), "{count}");
    // Nothing is reported about a backlog that was never read.
    for absent in ["fabric.execution.outbox.pending", "fabric.execution.jobs"] {
        assert_eq!(probe.value(absent, &[]), None);
    }
}

#[tokio::test]
async fn operational_data_has_no_http_endpoint() {
    let probe = Probe::new();
    let app = router(&probe).await;
    for path in [
        "/metrics",
        "/v1/metrics",
        "/debug",
        "/admin",
        "/v1/operations",
        "/health/metrics",
    ] {
        assert_eq!(
            send(&app, get(path)).await.0,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn assistance_is_measured_and_is_no_service_level_indicator() {
    let probe = Probe::new();
    let app = router(&probe).await;
    let request = |path: &str, kind: &str, body: &str| {
        Request::post(path)
            .header("content-type", kind)
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let draft = r#"{"task":"review_manifest","manifest":"["}"#;
    for _ in 0..3 {
        let call = request("/v1/assistance", "application/json", draft);
        assert_eq!(send(&app, call).await.0, StatusCode::OK);
    }
    let measured = [("http.route", "/v1/assistance"), ("outcome", "success")];
    assert_eq!(probe.value(DURATION, &measured), Some(3.0));
    assert_eq!(probe.count(SLI, &[]), 0.0);
    // The other new routes are part of the objective, and all of them are in the reviewed inventory.
    let validation = "/v1/workload-manifests/validation";
    let call = request(validation, "application/yaml", "[");
    assert_eq!(send(&app, call).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send(&app, get("/v1/session")).await.0, StatusCode::OK);
    let failed = send(&app, get("/v1/workload-catalog")).await.0;
    assert_eq!(failed, StatusCode::INTERNAL_SERVER_ERROR);
    let denied = send(&app, get("/v1/landing-zones")).await.0;
    assert_eq!(denied, StatusCode::FORBIDDEN);
    assert_eq!(probe.value(SLI, &[]), Some(2.0));
    assert_in_inventory(&probe.series());
}
