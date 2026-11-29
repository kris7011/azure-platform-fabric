# ADR 0011 — Persist bounded retries and preserve dead-letter history

**Status** Accepted

## Decision

Count each acquired generation against a durable per-cycle limit. Use database timestamps and exponential backoff with deterministic bounded jitter for transient failures and lease expiry. Apply permanent failures directly to `dead_lettered`. Store a classification and attempt outcome rather than raw diagnostic payload. Requeue through the worker CLI and retain the same job ID, prior attempts and monotonic generation.

## Consequences

Retries survive restarts and exhausted jobs remain inspectable. Administrators can open another bounded cycle after resolving the issue. Recovery may wait for a lease and then for backoff. Expiry consumes the attempt because a worker could have started processing before it stopped. [Dead-letter runbook](../runbooks/dead-letter-recovery.md)
