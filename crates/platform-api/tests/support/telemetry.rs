//! Reads what the SDK would export. These readers observe real instruments and spans in process.
//! The Phase 6 demo covers the network path to a collector, Prometheus and Tempo.

use std::{
    collections::BTreeMap,
    sync::{LazyLock, Once},
    time::Duration,
};

use opentelemetry::{global, trace::TracerProvider};
use opentelemetry_sdk::{
    metrics::{
        InMemoryMetricExporter, PeriodicReader, SdkMeterProvider,
        data::{AggregatedMetrics, MetricData},
    },
    trace::{InMemorySpanExporter, SdkTracerProvider, SpanData},
};
use platform_infrastructure::telemetry::{metrics::Metrics, sampler, trace_layer};
use serde_json::Value;
use tracing_subscriber::layer::SubscriberExt;

const INVENTORY: &str = include_str!("../../../../infra/observability/metrics.json");

/// One exported series. A histogram's value is its observation count.
#[derive(Clone, Debug)]
pub struct Series {
    pub name: String,
    pub labels: BTreeMap<String, String>,
    pub value: f64,
    pub sum: f64,
}

/// The metrics of one simulated process.
pub struct Probe {
    exporter: InMemoryMetricExporter,
    provider: SdkMeterProvider,
    pub metrics: Metrics,
}

impl Probe {
    pub fn new() -> Self {
        let exporter = InMemoryMetricExporter::default();
        // Only explicit flushes read the instruments during a test.
        let reader = PeriodicReader::builder(exporter.clone())
            .with_interval(Duration::from_secs(3600))
            .build();
        let provider = SdkMeterProvider::builder().with_reader(reader).build();
        let metrics = Metrics::new(&provider);
        Self {
            exporter,
            provider,
            metrics,
        }
    }

    pub fn series(&self) -> Vec<Series> {
        self.exporter.reset();
        self.provider.force_flush().unwrap();
        let exported = self.exporter.get_finished_metrics().unwrap();
        let mut output = Vec::new();
        for metric in exported
            .iter()
            .flat_map(|resource| resource.scope_metrics())
            .flat_map(|scope| scope.metrics())
        {
            match metric.data() {
                AggregatedMetrics::F64(data) => read(metric.name(), data, &mut output),
                AggregatedMetrics::U64(data) => read(metric.name(), data, &mut output),
                AggregatedMetrics::I64(data) => read(metric.name(), data, &mut output),
            }
        }
        output
    }

    /// The sum of the series that carry all of the given labels. `None` when there is none.
    pub fn value(&self, name: &str, labels: &[(&str, &str)]) -> Option<f64> {
        let matching: Vec<_> = self
            .series()
            .into_iter()
            .filter(|series| {
                series.name == name
                    && labels.iter().all(|(key, value)| {
                        series.labels.get(*key).map(String::as_str) == Some(*value)
                    })
            })
            .collect();
        (!matching.is_empty()).then(|| matching.iter().map(|series| series.value).sum())
    }

    pub fn count(&self, name: &str, labels: &[(&str, &str)]) -> f64 {
        self.value(name, labels).unwrap_or(0.0)
    }
}

trait Number: Copy {
    fn number(self) -> f64;
}

impl Number for f64 {
    fn number(self) -> f64 {
        self
    }
}

impl Number for u64 {
    fn number(self) -> f64 {
        self as f64
    }
}

impl Number for i64 {
    fn number(self) -> f64 {
        self as f64
    }
}

fn read<T: Number>(name: &str, data: &MetricData<T>, output: &mut Vec<Series>) {
    let mut push = |attributes: BTreeMap<String, String>, value: f64, sum: f64| {
        output.push(Series {
            name: name.to_owned(),
            labels: attributes,
            value,
            sum,
        });
    };
    macro_rules! labels {
        ($point:expr) => {
            $point
                .attributes()
                .map(|pair| (pair.key.to_string(), pair.value.to_string()))
                .collect()
        };
    }
    match data {
        MetricData::Gauge(gauge) => {
            for point in gauge.data_points() {
                push(labels!(point), point.value().number(), 0.0);
            }
        }
        MetricData::Sum(sum) => {
            for point in sum.data_points() {
                push(labels!(point), point.value().number(), 0.0);
            }
        }
        MetricData::Histogram(histogram) => {
            for point in histogram.data_points() {
                push(labels!(point), point.count() as f64, point.sum().number());
            }
        }
        MetricData::ExponentialHistogram(_) => panic!("{name} is not in the inventory"),
    }
}

/// Every exported name, label and label value must be listed in the reviewed inventory.
pub fn assert_in_inventory(series: &[Series]) {
    let inventory: Value = serde_json::from_str(INVENTORY).unwrap();
    for item in series {
        let listed = &inventory["instruments"][&item.name];
        assert!(listed.is_object(), "{} is not in the inventory", item.name);
        let labels = listed["labels"].as_object().unwrap();
        let names: Vec<_> = labels.keys().collect();
        let actual: Vec<_> = item.labels.keys().collect();
        assert_eq!(actual, names, "{}", item.name);
        for (label, value) in &item.labels {
            let allowed = labels[label].as_array().unwrap();
            assert!(
                allowed.iter().any(|allowed| allowed == value),
                "{} has an unlisted {label} value {value}",
                item.name
            );
        }
    }
}

static SPANS: LazyLock<InMemorySpanExporter> = LazyLock::new(InMemorySpanExporter::default);

/// Records every span of this test process, with the one global subscriber that a real process has.
/// Select spans by trace ID, because tests share the exporter.
pub fn record_spans() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let provider = SdkTracerProvider::builder()
            .with_sampler(sampler(1.0))
            .with_simple_exporter(SPANS.clone())
            .build();
        let layer = trace_layer(provider.tracer("azure-platform-fabric"));
        tracing::subscriber::set_global_default(tracing_subscriber::registry().with(layer))
            .unwrap();
        // Dispatch batches use the global provider, as they do in the worker process. Keeping the
        // provider also keeps its exporter, which clears its spans on shutdown.
        global::set_tracer_provider(provider);
    });
}

pub fn finished(filter: impl Fn(&SpanData) -> bool) -> Vec<SpanData> {
    let mut spans = SPANS.get_finished_spans().unwrap();
    spans.retain(filter);
    spans
}

pub fn spans_of(trace_id: &str) -> Vec<SpanData> {
    finished(|span| span.span_context.trace_id().to_string() == trace_id)
}

pub fn named<'a>(spans: &'a [SpanData], name: &str) -> &'a SpanData {
    let mut found = spans.iter().filter(|span| span.name == name);
    let first = found.next();
    assert!(found.next().is_none(), "more than one {name} span");
    first.unwrap_or_else(|| {
        let names: Vec<_> = spans.iter().map(|span| &span.name).collect();
        panic!("no {name} span in {names:?}")
    })
}

pub fn attribute(span: &SpanData, key: &str) -> Option<String> {
    let pair = span.attributes.iter().find(|pair| pair.key.as_str() == key);
    pair.map(|pair| pair.value.to_string())
}
