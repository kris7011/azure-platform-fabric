use axum::{
    extract::{MatchedPath, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue},
    middleware::Next,
    response::Response,
};
use platform_infrastructure::telemetry::{
    metrics::{HttpOutcome, Metrics, method_label},
    trace::TraceParent,
};
use tracing::{Instrument, field::Empty};
use uuid::Uuid;

use crate::error::{ApiError, Disabled, ErrorKind};

const HEADER: HeaderName = HeaderName::from_static("x-correlation-id");
const TRACEPARENT: &str = "traceparent";
const UNMATCHED: &str = "<unmatched>";

#[derive(Clone, Copy)]
pub struct CorrelationId(Uuid);

impl CorrelationId {
    pub fn value(self) -> Uuid {
        self.0
    }

    pub fn error(self, kind: ErrorKind) -> ApiError {
        ApiError::new(kind, self.0)
    }
}

pub async fn correlate(
    State(metrics): State<Metrics>,
    mut request: Request,
    next: Next,
) -> Response {
    let id = supplied_id(request.headers()).unwrap_or_else(Uuid::new_v4);
    let header_value =
        HeaderValue::from_str(&id.to_string()).expect("UUID is a valid header value");
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or(UNMATCHED, MatchedPath::as_str)
        .to_owned();
    let method = method_label(request.method().as_str());
    let span = tracing::info_span!("http.request", correlation_id = %id, method, route,
        otel.name = format!("{method} {route}"), otel.kind = "server", otel.status_code = Empty);
    // A malformed, oversized or repeated header starts a new trace. Correlation stays separate.
    if let Some(parent) = single_header(request.headers(), TRACEPARENT).and_then(TraceParent::parse)
    {
        parent.continue_in(&span);
    }
    request.extensions_mut().insert(CorrelationId(id));
    let exchange = metrics.begin_request(&route);

    async move {
        let mut response = next.run(request).await;
        response.headers_mut().insert(HEADER, header_value);
        let status = response.status().as_u16();
        let disabled = response.extensions().get::<Disabled>().is_some();
        let outcome = HttpOutcome::classify(status, disabled);
        if outcome == HttpOutcome::ServerError {
            tracing::Span::current().record("otel.status_code", "ERROR");
        }
        tracing::info!(
            status,
            duration_ms = exchange.elapsed().as_secs_f64() * 1_000.0,
            trace_id = TraceParent::current().map(|current| current.trace_id()),
            "request completed"
        );
        exchange.finish(outcome);
        response
    }
    .instrument(span)
    .await
}

fn supplied_id(headers: &HeaderMap) -> Option<Uuid> {
    single_header(headers, HEADER.as_str()).and_then(hyphenated_uuid)
}

pub fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let values = headers.get_all(name);
    let mut values = values.iter();
    let first = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(first)
}

pub fn hyphenated_uuid(value: &str) -> Option<Uuid> {
    if value.len() != 36 {
        return None;
    }
    Uuid::try_parse(value).ok()
}
