//! W3C trace context. Only the trace ID, parent span ID and sampled flag cross a process boundary.
//! `tracestate` and baggage are never read, stored or forwarded.

use std::time::SystemTime;

use opentelemetry::{
    Context, KeyValue, global,
    trace::{
        Link, Span as _, SpanBuilder, SpanContext, SpanId, SpanKind, Status, TraceContextExt,
        TraceFlags, TraceId, TraceState, Tracer,
    },
};
use platform_application::execution::{ClaimedJob, Lease};
use tracing::Span;
use tracing_opentelemetry::OpenTelemetrySpanExt;

use super::SCOPE;

const MAX_HEADER_BYTES: usize = 128;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TraceParent {
    trace_id: TraceId,
    span_id: SpanId,
    sampled: bool,
}

fn lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl TraceParent {
    /// Accepts exactly the version 00 layout. Later versions may append fields after the flags.
    pub fn parse(value: &str) -> Option<Self> {
        if !value.is_ascii() || !(55..=MAX_HEADER_BYTES).contains(&value.len()) {
            return None;
        }
        let (fields, rest) = value.split_at(55);
        let mut parts = fields.split('-');
        let (version, trace, span, flags) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let layout = parts.next().is_none()
            && (version.len(), trace.len(), span.len(), flags.len()) == (2, 32, 16, 2)
            && [version, trace, span, flags].into_iter().all(lower_hex);
        let supported = match version {
            "ff" => false,
            "00" => rest.is_empty(),
            _ => rest.is_empty() || rest.starts_with('-'),
        };
        if !layout || !supported {
            return None;
        }
        let parsed = Self {
            trace_id: TraceId::from_hex(trace).ok()?,
            span_id: SpanId::from_hex(span).ok()?,
            sampled: u8::from_str_radix(flags, 16).ok()? & 1 == 1,
        };
        (parsed.trace_id != TraceId::INVALID && parsed.span_id != SpanId::INVALID).then_some(parsed)
    }

    /// The position of the current span, or `None` while tracing is disabled.
    pub fn current() -> Option<Self> {
        let context = Span::current().context();
        let span = context.span();
        let span = span.span_context();
        span.is_valid().then(|| Self {
            trace_id: span.trace_id(),
            span_id: span.span_id(),
            sampled: span.is_sampled(),
        })
    }

    pub fn to_header(&self) -> String {
        format!(
            "00-{}-{}-0{}",
            self.trace_id,
            self.span_id,
            u8::from(self.sampled)
        )
    }

    pub fn trace_id(&self) -> String {
        self.trace_id.to_string()
    }

    fn remote(&self) -> SpanContext {
        let flags = if self.sampled {
            TraceFlags::SAMPLED
        } else {
            TraceFlags::default()
        };
        SpanContext::new(
            self.trace_id,
            self.span_id,
            flags,
            true,
            TraceState::default(),
        )
    }

    /// Makes `span` a child of this position. Call it before the span is first entered.
    pub fn continue_in(&self, span: &Span) {
        // An error only means that no trace layer is installed.
        let _ = span.set_parent(Context::new().with_remote_span_context(self.remote()));
    }

    /// Relates `span` to this position without claiming that it ran inside it.
    pub fn link_to(&self, span: &Span) {
        span.add_link(self.remote());
    }
}

/// How an execution attempt relates to the request that enqueued it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Origin {
    /// Written before trace persistence, or while tracing was disabled.
    Unknown,
    /// Within the original attempt budget the attempt continues the producer's trace.
    Continued(TraceParent),
    /// An operator requeued the job. The attempt starts a new trace that links to the producer.
    Requeued(TraceParent),
}

impl Origin {
    pub fn new(stored: Option<&str>, first_budget: bool) -> Self {
        match stored.and_then(TraceParent::parse) {
            None => Self::Unknown,
            Some(parent) if first_budget => Self::Continued(parent),
            Some(parent) => Self::Requeued(parent),
        }
    }

    /// The span of one attempt. A retry is a sibling of the attempt before it, because both were
    /// caused by the same message.
    pub fn attempt_span(&self, job: &ClaimedJob) -> Span {
        let Lease {
            job_id,
            worker_id,
            generation,
        } = job.lease;
        let correlation_id = job.correlation_id;
        let span = tracing::info_span!("execution.attempt", %job_id, generation, %correlation_id, %worker_id,
            otel.kind = "consumer");
        match self {
            Self::Unknown => {}
            Self::Continued(parent) => parent.continue_in(&span),
            Self::Requeued(parent) => parent.link_to(&span),
        }
        span
    }
}

/// Records one finished dispatch batch as its own trace with a link per message. A batch serves many
/// requests, so it cannot be the child of any single one.
pub(crate) fn record_dispatch(start: SystemTime, messages: &[Option<String>]) {
    let links = messages
        .iter()
        .filter_map(|message| TraceParent::parse(message.as_deref()?))
        .map(|parent| Link::new(parent.remote(), Vec::new(), 0))
        .collect();
    let builder = SpanBuilder::from_name("execution.dispatch")
        .with_kind(SpanKind::Internal)
        .with_start_time(start)
        .with_links(links)
        .with_attributes([KeyValue::new(
            "messaging.batch.message_count",
            i64::try_from(messages.len()).unwrap_or(i64::MAX),
        )]);
    let mut span = global::tracer(SCOPE).build_with_context(builder, &Context::new());
    span.set_status(Status::Ok);
    span.end();
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

    #[test]
    fn parses_valid_contexts_and_normalizes_the_stored_form() {
        let parent = TraceParent::parse(VALID).unwrap();
        assert_eq!(parent.to_header(), VALID);
        assert_eq!(parent.trace_id(), "0af7651916cd43dd8448eb211c80319c");
        // Only the sampled bit is kept, and a later version is stored in the version 00 form.
        let later = VALID.replacen("00-", "cc-", 1).replace("-01", "-ff") + "-future";
        assert_eq!(TraceParent::parse(&later).unwrap().to_header(), VALID);
        let unsampled = VALID.replace("-01", "-02");
        assert!(
            TraceParent::parse(&unsampled)
                .unwrap()
                .to_header()
                .ends_with("-00")
        );
    }

    #[test]
    fn rejects_malformed_and_unbounded_contexts() {
        let zero_trace = VALID.replace("0af7651916cd43dd8448eb211c80319c", &"0".repeat(32));
        let zero_span = VALID.replace("b7ad6b7169203331", &"0".repeat(16));
        let long = VALID.replacen("00-", "cc-", 1) + "-" + &"a".repeat(MAX_HEADER_BYTES);
        for value in [
            "",
            "00",
            &VALID[..54],
            &VALID.to_uppercase(),
            &VALID.replacen("00-", "ff-", 1),
            &format!("{VALID}-extra"),
            &format!("{VALID} "),
            &format!("{}x", VALID.replacen("00-", "cc-", 1)),
            &VALID.replace('-', "_"),
            &VALID.replace("b7ad", "zzzz"),
            &VALID.replace("8448", "84-8"),
            &"\u{e9}".repeat(40),
            &zero_trace,
            &zero_span,
            &long,
        ] {
            assert_eq!(TraceParent::parse(value), None, "{value}");
        }
    }

    #[test]
    fn origin_depends_on_the_attempt_budget_and_tolerates_missing_context() {
        let parent = TraceParent::parse(VALID).unwrap();
        assert_eq!(
            Origin::new(Some(VALID), true),
            Origin::Continued(parent.clone())
        );
        assert_eq!(Origin::new(Some(VALID), false), Origin::Requeued(parent));
        assert_eq!(Origin::new(None, true), Origin::Unknown);
        assert_eq!(Origin::new(Some("corrupt"), true), Origin::Unknown);
    }
}
