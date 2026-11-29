# ADR 0010 — Fence job updates with renewable PostgreSQL leases

**Status** Accepted

## Decision

Lock an eligible job row, advance its attempt generation, record the worker ID and expiry, and commit a running attempt before invoking a handler. Use PostgreSQL time for schedules. Renew and finalize only a matching owner and generation. Check expiry after acquiring the job row lock. Run bounded concurrent Tokio tasks with a heartbeat while handler computation is pending. Keep database transactions out of handler computation.

## Consequences

Workers can share the queue and recover from process loss. A stale worker cannot update a reclaimed attempt even if it shares an identity with the replacement process. The database host clock must be reasonably stable. An already fenced short transaction owns the job row until it commits or rolls back, so recovery skips it. [PostgreSQL clock functions](https://www.postgresql.org/docs/17/functions-datetime.html#FUNCTIONS-DATETIME-CURRENT) · [Storage adapter](../../crates/platform-infrastructure/src/postgres/execution.rs)
