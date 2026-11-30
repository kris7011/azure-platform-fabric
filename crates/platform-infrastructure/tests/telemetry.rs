//! Exporter lifecycle against sockets that refuse, ignore or stall an export.

use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use opentelemetry::trace::{Span, Tracer, TracerProvider};
use opentelemetry_sdk::{
    error::OTelSdkResult,
    trace::{BatchSpanProcessor, SdkTracerProvider, SpanData, SpanExporter},
};
use platform_infrastructure::{
    config::{TelemetryConfig, TelemetryMode},
    telemetry::{Telemetry, batch_config, metrics::HttpOutcome},
};
use tokio::net::TcpListener;

fn config(endpoint: String, export_timeout: Duration) -> TelemetryConfig {
    TelemetryConfig {
        mode: TelemetryMode::Otlp { endpoint },
        sample_ratio: 1.0,
        export_timeout,
        queue_size: 64,
        metric_interval: Duration::from_secs(60),
        state_interval: Duration::from_secs(60),
    }
}

/// Accepts connections and never answers them.
async fn silent_collector() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    endpoint
}

/// Records one span and one request, and returns how long that took.
fn work(telemetry: &Telemetry) -> Duration {
    let start = Instant::now();
    let tracer = telemetry.tracer().expect("tracing is enabled");
    tracer.start("work").end();
    let request = telemetry.metrics().begin_request("/v1/workloads");
    request.finish(HttpOutcome::Success);
    start.elapsed()
}

#[tokio::test]
async fn disabled_telemetry_creates_no_exporter() {
    let mut disabled = config(String::new(), Duration::from_secs(1));
    disabled.mode = TelemetryMode::Disabled;
    let telemetry = Telemetry::start("platform-test", &disabled).unwrap();
    assert!(telemetry.tracer().is_none());
    let request = telemetry.metrics().begin_request("/v1/workloads");
    request.finish(HttpOutcome::Success);
    assert!(telemetry.shutdown(Duration::from_millis(1)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unavailable_collector_neither_delays_work_nor_shutdown() {
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let start = Instant::now();
    let telemetry =
        Telemetry::start("platform-test", &config(endpoint, Duration::from_secs(1))).unwrap();
    assert!(work(&telemetry) < Duration::from_millis(500));
    assert!(!telemetry.shutdown(Duration::from_secs(5)).await);
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_export_timeout_ends_an_export_that_gets_no_answer() {
    let endpoint = silent_collector().await;
    let telemetry = Telemetry::start(
        "platform-test",
        &config(endpoint, Duration::from_millis(200)),
    )
    .unwrap();
    assert!(work(&telemetry) < Duration::from_millis(500));
    let start = Instant::now();
    assert!(!telemetry.shutdown(Duration::from_secs(30)).await);
    // Two signals, each limited to 200 ms. The default timeout would take at least 10 seconds.
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_shutdown_limit_holds_when_an_export_does_not_end() {
    let endpoint = silent_collector().await;
    let telemetry =
        Telemetry::start("platform-test", &config(endpoint, Duration::from_secs(60))).unwrap();
    work(&telemetry);
    let start = Instant::now();
    assert!(!telemetry.shutdown(Duration::from_millis(300)).await);
    assert!(start.elapsed() < Duration::from_secs(3));
}

/// Blocks its first export until released, like a collector that stopped reading.
#[derive(Clone, Debug, Default)]
struct Stalled {
    released: Arc<(Mutex<bool>, Condvar)>,
    exported: Arc<AtomicUsize>,
}

impl SpanExporter for Stalled {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        let (released, changed) = &*self.released;
        let mut released = released.lock().unwrap();
        while !*released {
            released = changed.wait(released).unwrap();
        }
        self.exported.fetch_add(batch.len(), Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn a_full_queue_drops_spans_instead_of_growing_or_blocking() {
    const QUEUE: usize = 64;
    let exporter = Stalled::default();
    let provider = SdkTracerProvider::builder()
        .with_span_processor(
            BatchSpanProcessor::builder(exporter.clone())
                .with_batch_config(batch_config(QUEUE))
                .build(),
        )
        .build();
    let tracer = provider.tracer("test");
    let start = Instant::now();
    for _ in 0..20_000 {
        tracer.start("work").end();
    }
    assert!(start.elapsed() < Duration::from_secs(5));
    let (released, changed) = &*exporter.released;
    *released.lock().unwrap() = true;
    changed.notify_all();
    provider
        .shutdown_with_timeout(Duration::from_secs(10))
        .unwrap();
    let exported = exporter.exported.load(Ordering::SeqCst);
    // At most one batch in flight and one full queue survive.
    assert!((1..=2 * QUEUE).contains(&exported), "{exported}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caller_is_never_blocked_by_a_full_export_queue() {
    let endpoint = silent_collector().await;
    let telemetry =
        Telemetry::start("platform-test", &config(endpoint, Duration::from_secs(60))).unwrap();
    let start = Instant::now();
    for _ in 0..5_000 {
        work(&telemetry);
    }
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(!telemetry.shutdown(Duration::from_millis(200)).await);
}
