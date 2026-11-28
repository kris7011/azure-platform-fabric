use std::time::Instant;

use axum::{
    extract::{MatchedPath, Request},
    http::{HeaderMap, HeaderName, HeaderValue},
    middleware::Next,
    response::Response,
};
use tracing::Instrument;
use uuid::Uuid;

use crate::error::{ApiError, ErrorKind};

const HEADER: HeaderName = HeaderName::from_static("x-correlation-id");

#[derive(Clone, Copy)]
pub struct CorrelationId(Uuid);

impl CorrelationId {
    pub fn error(self, kind: ErrorKind) -> ApiError {
        ApiError::new(kind, self.0)
    }
}

pub async fn correlate(mut request: Request, next: Next) -> Response {
    let id = supplied_id(request.headers()).unwrap_or_else(Uuid::new_v4);
    let header_value =
        HeaderValue::from_str(&id.to_string()).expect("UUID is a valid header value");
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("<unmatched>", MatchedPath::as_str);
    let span = tracing::info_span!("http.request", correlation_id = %id, method = %request.method(), route);
    request.extensions_mut().insert(CorrelationId(id));
    let start = Instant::now();

    async move {
        let mut response = next.run(request).await;
        response.headers_mut().insert(HEADER, header_value);
        tracing::info!(
            status = response.status().as_u16(),
            duration_ms = start.elapsed().as_secs_f64() * 1_000.0,
            "request completed"
        );
        response
    }
    .instrument(span)
    .await
}

fn supplied_id(headers: &HeaderMap) -> Option<Uuid> {
    let values = headers.get_all(HEADER);
    let mut values = values.iter();
    let id = values.next()?.to_str().ok()?;
    if id.len() != 36 || values.next().is_some() {
        return None;
    }
    Uuid::try_parse(id).ok()
}
