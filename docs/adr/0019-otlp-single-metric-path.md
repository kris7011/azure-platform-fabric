# ADR 0019 — Export traces and metrics over OTLP through one collector

**Status** Accepted

## Decision

Keep OpenTelemetry in the infrastructure crate and instrument with `tracing` spans and one `Metrics` type. Send both signals to a local collector. Prometheus scrapes the collector, and the applications expose no metrics endpoint. Telemetry is disabled by default. Endpoints must be loopback, private or single-label, and `OTEL_` variables are refused while it is enabled. Queues are bounded, exports have a timeout, and shutdown has a deadline.

## Alternatives

A Prometheus endpoint in each process would be simpler for metrics. It adds an operational listener beside an API that has no separate administrative network, a second client library, and a second path for the same numbers if OTLP is added later. Prometheus can also receive OTLP directly, which would remove the collector and with it the place where attributes are filtered and traces are routed. The `metrics` facade crate decouples code from OpenTelemetry but adds a layer with a single implementation.

## Consequences

The collector is a single point of telemetry failure, so its outage has its own alert and suppresses the alerts that would otherwise report a service outage. Cumulative counters survive a gap. The SDK, gRPC and protobuf crates add 35 packages to the lockfile, confined to one crate by the boundary check. [Local observability](../observability.md)
