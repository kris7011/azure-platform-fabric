# ADR 0002 — Persist the Phase 1 catalog in PostgreSQL

**Status** Accepted

## Context

Phase 1 needs a real operation that exercises storage, migrations, conflict handling, and the HTTP contract. Declarative commands, stream versions, and durable event delivery require separate design and tests.

## Decision

Persist workload name and owner in a single PostgreSQL table. Use a primary key, slug constraints, and a parameterized insert that resolves duplicates atomically. Run embedded SQLx migrations before opening the HTTP listener. Test against an isolated PostgreSQL database using the same migrations.

## Consequences

PostgreSQL provides a single source of truth for current ownership and enforces uniqueness under concurrent writes. Lost-response retries return a conflict after a successful initial write. Rows have no change history. Startup migrations simplify local operation and require DDL privileges on the configured database. Before a multi-replica deployment, separate migration and runtime roles and define migration ordering.
