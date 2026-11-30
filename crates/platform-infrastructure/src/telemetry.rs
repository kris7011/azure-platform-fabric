//! OpenTelemetry adapters. Application correctness never depends on an export succeeding: the queues
//! are bounded, a full queue drops telemetry, and every export and shutdown has a deadline.

pub mod metrics;
pub mod trace;

use std::{
    fmt,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use opentelemetry::{KeyValue, global, trace::TracerProvider};
use opentelemetry_otlp::{
    ExporterBuildError, MetricExporter, RetryPolicy, SpanExporter as OtlpSpanExporter,
    WithExportConfig, WithTonicConfig,
};
use opentelemetry_sdk::{
    Resource,
    error::OTelSdkResult,
    metrics::{PeriodicReader, SdkMeterProvider, Temporality},
    metrics::{data::ResourceMetrics, exporter::PushMetricExporter},
    trace::{
        BatchConfig, BatchConfigBuilder, BatchSpanProcessor, ParentBasedSampler, Sampler,
        SdkTracer, SdkTracerProvider, SpanData, SpanExporter,
    },
};
use tokio::{sync::oneshot, time::timeout};
use tracing_subscriber::{Layer, filter::filter_fn, registry::LookupSpan};
use uuid::Uuid;

use crate::{
    config::{TelemetryConfig, TelemetryMode},
    telemetry::metrics::Metrics,
};

pub(crate) const SCOPE: &str = "azure-platform-fabric";

/// Spans with this target reach the trace exporter and never change the JSON log output.
pub const TRACE_TARGET: &str = "fabric.trace";

/// Upper bound for flushing telemetry during process shutdown.
pub const SHUTDOWN_LIMIT: Duration = Duration::from_secs(3);

/// Owns the exporters of one process.
pub struct Telemetry {
    providers: Option<(SdkTracerProvider, SdkMeterProvider)>,
    metrics: Metrics,
}

impl Telemetry {
    pub fn disabled() -> Self {
        Self {
            providers: None,
            metrics: Metrics::disabled(),
        }
    }

    /// Requires a Tokio runtime because the OTLP channel runs on it. Connecting is lazy, so an
    /// unavailable collector never delays or prevents startup.
    pub fn start(
        service: &'static str,
        config: &TelemetryConfig,
    ) -> Result<Self, ExporterBuildError> {
        let TelemetryMode::Otlp { endpoint } = &config.mode else {
            return Ok(Self::disabled());
        };
        // Built from nothing. Environment detectors could otherwise add or override attributes.
        let resource = Resource::builder_empty()
            .with_attributes([
                KeyValue::new("service.namespace", "azure-platform-fabric"),
                KeyValue::new("service.name", service),
                KeyValue::new("service.version", env!("CARGO_PKG_VERSION")),
                KeyValue::new("service.instance.id", Uuid::new_v4().to_string()),
            ])
            .build();
        // The SDK retries on the next batch or interval. Retrying inside one export would extend it
        // past its timeout, and a server-supplied delay could stall it for 30 seconds.
        let spans = OtlpSpanExporter::builder()
            .with_tonic()
            .with_endpoint(endpoint)
            .with_timeout(config.export_timeout)
            .with_retry_policy(RetryPolicy::disabled())
            .build()?;
        let measurements = MetricExporter::builder()
            .with_tonic()
            .with_endpoint(endpoint)
            .with_timeout(config.export_timeout)
            .with_retry_policy(RetryPolicy::disabled())
            .with_temporality(Temporality::Cumulative)
            .build()?;
        let tracer = SdkTracerProvider::builder()
            .with_resource(resource.clone())
            .with_sampler(sampler(config.sample_ratio))
            .with_max_attributes_per_span(32)
            .with_max_events_per_span(16)
            .with_max_links_per_span(64)
            .with_span_processor(
                BatchSpanProcessor::builder(Monitored::new(spans, "traces"))
                    .with_batch_config(batch_config(config.queue_size))
                    .build(),
            )
            .build();
        let meter = SdkMeterProvider::builder()
            .with_resource(resource)
            .with_reader(
                PeriodicReader::builder(Monitored::new(measurements, "metrics"))
                    .with_interval(config.metric_interval)
                    .build(),
            )
            .build();
        let metrics = Metrics::new(&meter);
        Ok(Self {
            providers: Some((tracer, meter)),
            metrics,
        })
    }

    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    /// Makes this process's tracer available to spans that are recorded after the fact.
    pub(crate) fn install(&self) {
        if let Some((tracer, _)) = &self.providers {
            global::set_tracer_provider(tracer.clone());
        }
    }

    pub fn tracer(&self) -> Option<SdkTracer> {
        let (tracer, _) = self.providers.as_ref()?;
        Some(tracer.tracer(SCOPE))
    }

    /// Flushes within the limit and then gives up. The flush runs on its own thread because dropping
    /// a Tokio runtime would wait for a stuck blocking task.
    pub async fn shutdown(self, limit: Duration) -> bool {
        let Some((tracer, meter)) = self.providers else {
            return true;
        };
        let (done, finished) = oneshot::channel();
        std::thread::spawn(move || {
            let traces = tracer.shutdown_with_timeout(limit).is_ok();
            let metrics = meter.shutdown_with_timeout(limit).is_ok();
            let _ = done.send(traces && metrics);
        });
        let flushed = matches!(timeout(limit, finished).await, Ok(Ok(true)));
        if !flushed {
            tracing::warn!("telemetry was not completely flushed before shutdown");
        }
        flushed
    }
}

/// Holds at most `queue_size` finished spans while the collector is slow. Later spans are dropped.
pub fn batch_config(queue_size: usize) -> BatchConfig {
    BatchConfigBuilder::default()
        .with_max_queue_size(queue_size)
        .with_max_export_batch_size(queue_size.min(512))
        .with_scheduled_delay(Duration::from_secs(1))
        .build()
}

/// A caller's sampled flag is a hint from outside the trust boundary. The local ratio decides for
/// every remote parent, by trace ID, so the API and the worker keep the same traces.
pub fn sampler(ratio: f64) -> ParentBasedSampler {
    let local = || Sampler::TraceIdRatioBased(ratio);
    Sampler::parent_based(local())
        .with_remote_parent_sampled(local())
        .with_remote_parent_not_sampled(local())
}

/// Exports platform spans only. Log events stay in the JSON log, and spans of dependencies, which
/// could carry statements or addresses, are never exported.
pub fn trace_layer<S>(tracer: SdkTracer) -> impl Layer<S> + Send + Sync
where
    S: tracing::Subscriber + for<'span> LookupSpan<'span> + Send + Sync,
{
    tracing_opentelemetry::layer()
        .with_location(false)
        .with_threads(false)
        .with_target(false)
        .with_tracked_inactivity(false)
        .with_tracer(tracer)
        .with_filter(filter_fn(|metadata| {
            metadata.is_span()
                && (metadata.target() == TRACE_TARGET || metadata.target().starts_with("platform_"))
        }))
}

/// Logs the first failure and the recovery of an export path, not every attempt.
struct Monitored<E> {
    inner: E,
    signal: &'static str,
    failing: AtomicBool,
}

impl<E> Monitored<E> {
    fn new(inner: E, signal: &'static str) -> Self {
        Self {
            inner,
            signal,
            failing: AtomicBool::new(false),
        }
    }

    fn observe(&self, result: OTelSdkResult) -> OTelSdkResult {
        let failed = result.is_err();
        if self.failing.swap(failed, Ordering::Relaxed) != failed {
            if failed {
                tracing::warn!(signal = self.signal, "telemetry export failed");
            } else {
                tracing::info!(signal = self.signal, "telemetry export recovered");
            }
        }
        result
    }
}

impl<E> fmt::Debug for Monitored<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Monitored")
            .field("signal", &self.signal)
            .finish_non_exhaustive()
    }
}

impl<E: SpanExporter> SpanExporter for Monitored<E> {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        self.observe(self.inner.export(batch).await)
    }

    fn shutdown_with_timeout(&self, limit: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(limit)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.inner.set_resource(resource);
    }
}

impl<E: PushMetricExporter> PushMetricExporter for Monitored<E> {
    async fn export(&self, metrics: &ResourceMetrics) -> OTelSdkResult {
        self.observe(self.inner.export(metrics).await)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn shutdown_with_timeout(&self, limit: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(limit)
    }

    fn temporality(&self) -> Temporality {
        self.inner.temporality()
    }
}
