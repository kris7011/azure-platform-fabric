# ADR 0021 — Decide indicators where the outcome is known

**Status** Accepted

## Decision

Classify eligibility, success and timeliness in the process that knows them and export monotonic counters for the indicators. Count after the commit. Read backlog and state from PostgreSQL in bounded samples by the API only, and aggregate them with `max`. Count local commands in a table. Require a minimum number of events before any ratio exists.

## Alternatives

Deriving indicators from HTTP status codes in PromQL cannot tell a disabled subsystem from an outage or a slow cancellation from a fast one. Histogram buckets can express a latency objective only at bucket boundaries and depend on the exporter keeping them. A PostgreSQL exporter would add credentials, a container and server-wide metrics that say nothing about outbox semantics. Sampling in every process would report the same backlog from each replica. A Pushgateway for local commands would lose their totals at restart.

## Consequences

Changing a threshold needs a release, and old data keeps the old threshold. A crash between commit and export loses increments, so counters can be too low and durable rows remain the authority. Few events give no answer instead of a misleading one. [Service objectives](../slo.md)
