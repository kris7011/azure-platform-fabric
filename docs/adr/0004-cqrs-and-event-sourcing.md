# ADR 0004 — Separate workload commands and queries with event sourcing

**Status** Accepted. Supersedes [ADR 0002](0002-postgresql-catalog.md) for workload persistence.

## Context

Declarative intent needs a durable change history, a stable catalog API and a deterministic way to recover read state. The five-crate workspace already provides independent domain and application layers.

## Decision

Use `WorkloadCommands` and `WorkloadQueries` with separate application ports. The command handler loads a workload stream and applies versioned domain events before committing. The query handler reads a persisted workload projection and accesses ordered envelopes for event history. The two logical models share PostgreSQL and one deployment. The three event kinds express legacy registration, first manifest submission, and manifest replacement. A PUT can attach a first manifest to a previously registered workload.

## Consequences

Event history is the workload source of truth. A successful command leaves enough information to reconstruct state or return its original response. Command cost grows with the history of its workload because it replays the full stream. Projection reads stay bounded and do not rehydrate aggregates. The application uses `uuid` for typed command, event and correlation identities independent of transport and storage. The boundary check permits that dependency explicitly. [Domain transitions](../../crates/platform-domain/src/intent.rs) · [Application ports](../../crates/platform-application/src/lib.rs)
