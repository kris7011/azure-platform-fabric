# ADR 0012 — Commit local effects with receipts and repair from durable evidence

**Status** Accepted

## Decision

Use the job ID as the local idempotency key. Commit the desired-state pointer, typed result receipt and successful attempt acknowledgement together. Advance the desired-state pointer only for a higher stream version. Persist `superseded` for a completed older job and retain its result. Recover expired leases on polling. Use the local reconciliation command to restore missing jobs with dispatch evidence and reconstruct missing or behind desired-state pointers from existing receipts.

## Consequences

An ambiguous local commit response cannot duplicate a logical effect. Repair can reuse durable evidence while normal workers continue. A result from an external system cannot share this database transaction. Future handlers need provider idempotency keys or outcome lookup and their own reconciliation rules. [Execution boundaries](../durable-execution.md) · [Worker recovery](../runbooks/worker-recovery.md)
