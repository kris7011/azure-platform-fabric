# ADR 0020 — Persist the producer position and choose span relations by cause

**Status** Accepted

## Decision

Accept one strictly parsed `traceparent`. Store the normalized position of the producer span in a nullable outbox column, written in the event transaction. An attempt within the original budget is a child of the producer. An attempt after an operator requeue starts a new trace with a link. A dispatch batch has its own trace with one link for each message. Ignore `tracestate` and baggage.

## Alternatives

Links for every attempt would keep traces short, but the common case is one request and one attempt seconds later, and a single trace answers the usual question directly. Making a retry the child of the failed attempt would claim a cause that does not exist, and the failed attempt may have left no span at all. Putting the context into the event payload would change a versioned contract and the digests that depend on it. Storing whole headers would keep unbounded caller data.

## Consequences

Traces survive process restarts because the database is the carrier. A requeued job needs two lookups. Historical messages have no parent. A caller can choose the trace ID, so it is never used for authorization or as evidence. [Trace propagation](../observability.md#trace-propagation)
