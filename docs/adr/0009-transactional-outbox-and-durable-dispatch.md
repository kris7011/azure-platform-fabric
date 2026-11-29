# ADR 0009 — Commit executable intent to an outbox

**Status** Accepted

## Decision

Write one `reconcile_workload` message in the existing PostgreSQL command transaction for each newly committed manifest submission or update. Legacy JSON registrations are catalog-only. Keep the immutable source event as the source of stream, correlation and causation metadata. Use the outbox ID as the eventual job ID. Lock eligible outbox rows with `SKIP LOCKED` and atomically insert jobs and mark their messages as dispatched. Migration `0003` starts with an empty outbox and leaves historical events available for catalog replay.

## Consequences

The API can accept intent without a running worker. A failed write or dispatch leaves no partial state. Polling adds latency and load on the primary database. A committed message may produce multiple execution attempts, bounded by the job's retry budget. [PostgreSQL queue locking](https://www.postgresql.org/docs/17/sql-select.html#SQL-FOR-UPDATE-SHARE) · [Migration](../../migrations/0003_durable_execution.sql)
